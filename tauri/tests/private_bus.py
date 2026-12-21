"""Run with dbus-run-session -- python3 private_bus.py PATH_TO_DAEMON."""
import json, os, subprocess, threading, time, unittest
import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib
import daemon_integration as fixture

address = os.environ['DBUS_SESSION_BUS_ADDRESS']
assert address.startswith('unix:path=/tmp/') and not os.environ.get('DISPLAY')
DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
nm = 'org.freedesktop.NetworkManager'
name = dbus.service.BusName(nm, bus)
path = '/org/freedesktop/NetworkManager/Settings'

class Manager(dbus.service.Object):
    @dbus.service.method(nm+'.Settings', in_signature='s', out_signature='o')
    def GetConnectionByUuid(self, uuid):
        return path+'/'+uuid[0]

    @dbus.service.signal(nm, signature='o')
    def DeviceRemoved(self, device):
        pass

class Profile(dbus.service.Object):
    @dbus.service.method(nm+'.Settings.Connection', out_signature='a{sa{sv}}')
    def GetSettings(self):
        key = self._object_path[-1]
        uuid = '-'.join(key*n for n in (8,4,4,4,12))
        ssid = 'Open' if key == 'd' else 'Network '+key.upper()
        return {'connection':{'uuid':uuid,'id':'Bus '+ssid},
                '802-11-wireless':{'ssid':dbus.ByteArray(ssid.encode())}}

manager = Manager(bus, path)
profiles = [Profile(bus, path+'/'+k) for k in 'abcd']
threading.Thread(target=GLib.MainLoop().run,daemon=True).start()

class BusCases(fixture.Integration):
    def start(self):
        self.env['DBUS_SYSTEM_BUS_ADDRESS'] = address
        super().start()

    def signal(self):
        manager.DeviceRemoved('/org/freedesktop/NetworkManager/Devices/2')

    def test_network_events(self):
        self.assertTrue(all(n['name'].startswith('Bus ') for n in self.status()['networks']))
        self.assertNotIn('connection.id,802-11', (self.root/'calls').read_text())
        self.wait(lambda:'curl ' in (self.root/'calls').read_text())
        (self.root/'fail').write_text('a')
        self.signal()
        self.wait(lambda:'cloudflare' in (self.root/'calls').read_text(),5)
        (self.root/'iface').write_text('wlan-next')
        self.signal()
        self.wait(lambda:(self.root/'calls').read_text().count('cloudflare')>=2,5)
        time.sleep(.6)
        self.assertNotIn("'up'",(self.root/'calls').read_text())
        (self.root/'broken').touch()
        self.signal()
        self.wait(lambda:not self.status()['networks'],5)
        self.command('--disable')
        (self.root/'iface').write_text('')
        self.signal()
        self.wait(lambda:not self.status()['interface'],5)
        self.assertFalse(self.status()['enabled'])

    def test_history_survives_inventory_loss(self):
        # Use the real measurement path so all three profiles have distinct IDs.
        self.command('--test')
        self.wait(lambda:len(self.status()['networks']) == 3 and
                  all(n['measurement'] for n in self.status()['networks']) and
                  self.status()['current'].startswith('aaaa'))
        self.command('--disable')
        scores = lambda rows:{n['uuid']: n['measurement'] for n in rows}
        expected = scores(self.status()['networks'])
        saved = self.config/'internet-swap/settings.json'
        def retained():
            self.assertEqual(scores(json.loads(saved.read_text())['networks']),expected)
        retained()
        for failure in ('broken','iface'):
            marker = self.root/failure
            marker.write_text('')
            self.signal()
            self.wait(lambda:not self.status()['networks'],5)
            calls = (self.root/'calls').read_text().count("'up'")
            self.assertTrue(self.command('--enable')['ok'])
            self.assertIn('error',self.command('--connect',next(iter(expected))))
            self.assertTrue(self.command('--disable')['ok'])
            retained()
            self.process.terminate()
            self.process.wait(timeout=5)
            self.process.stderr.close()
            self.process = subprocess.Popen([str(fixture.BINARY),'--daemon'],env=self.env,stderr=subprocess.PIPE)
            self.wait(lambda:self.status().get('phase') in ('unavailable','paused'),6)
            self.assertEqual(self.status()['networks'],[])
            self.assertFalse(self.status()['enabled'])
            marker.unlink()
            self.signal()
            self.wait(lambda:len(self.status()['networks'])==3,7)
            self.assertEqual(scores(self.status()['networks']), expected)
            self.assertEqual((self.root/'calls').read_text().count("'up'"),calls)
            retained()

    def test_healthy_outage(self):
        calls = lambda:(self.root/'calls').read_text().count('gstatic')
        self.wait(lambda:calls()>=4,20)
        time.sleep(.15)
        start=time.monotonic()
        (self.root/'fail').write_text('a')
        self.wait(lambda:calls()>=5,18)
        print('healthy outage to probe seconds', round(time.monotonic()-start,2))
        self.wait(lambda:(self.root/'active').read_text()!='a',9)
        print('healthy outage to fallback seconds', round(time.monotonic()-start,2))

if __name__=='__main__':
    unittest.main(verbosity=2, defaultTest=['BusCases.test_history_survives_inventory_loss','BusCases.test_network_events','BusCases.test_healthy_outage'])
