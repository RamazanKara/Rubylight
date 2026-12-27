"""Private login and owner consent for the live Nightjar Work smoke test."""
import json, os, secrets, subprocess, threading, time
from pathlib import Path
import dbus.mainloop.glib, dbus.service
from gi.repository import GLib
from e2e import profile, start_host, wait_ready
from mcp_e2e import load_manifest, probe_process_started_unix_ms
from nightjar import approve

card = os.getenv('RL_WORK_CARD')
if (os.uname().nodename != 'work-smoke' or os.getenv('RL_INNER') != '1' or
        [str(p) for p in Path('/dev/dri').glob('*')] != ([card] if card else []) or
        any(Path(p).exists() for p in ['/dev/input', '/dev/snd', '/run/dbus/system_bus_socket'])):
    raise SystemExit('use tests/linux/work.sh')

# session.sh started this bus inside the new PID and network namespaces.
os.environ.update(DBUS_SYSTEM_BUS_ADDRESS=os.environ['DBUS_SESSION_BUS_ADDRESS'], XDG_SESSION_ID='c1')
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
root = dbus.ObjectPath('/org/freedesktop/login1')
properties = 'org.freedesktop.DBus.Properties'


class Login(dbus.service.Object):
    locked = False

    @dbus.service.method('org.freedesktop.login1.Manager', 's', 'o')
    def GetSession(self, name):
        return root

    @dbus.service.method(properties, 's', 'a{sv}')
    def GetAll(self, interface):
        return dict(User=(dbus.UInt32(os.getuid()), root), Seat=('seat0', root),
                    Leader=dbus.UInt32(os.getpid()), TimestampMonotonic=dbus.UInt64(1),
                    Active=True, Remote=False, LockedHint=self.locked, Type='wayland')

    @dbus.service.method(properties, 'ss', 'v')
    def Get(self, interface, name):
        return self.GetAll(interface)[name]

    @dbus.service.method('org.freedesktop.login1.Session', 'b')
    def SetLockedHint(self, locked):
        self.locked = locked
        self.PropertiesChanged('org.freedesktop.login1.Session', dict(LockedHint=locked), [])

    @dbus.service.signal(properties, 'sa{sv}as')
    def PropertiesChanged(self, interface, changed, invalidated):
        pass


login = Login(dbus.service.BusName('org.freedesktop.login1', bus=dbus.SessionBus()), root)
threading.Thread(target=GLib.MainLoop().run, daemon=True).start()
work = Path('/work/probe')
profile(work / 'config', 48523, [] if card else ['encoder=software'])
(work / 'config/workstation.json').write_text(json.dumps(dict(
    enabled=True, port=55421, presentation_default='desktop',
    picture=dict(zip(('height', 'fps'), map(int, os.environ['RL_WORK_PICTURE'].split()))),
    applications=[dict(id=1, name='Terminal', path='/usr/bin/xterm')])))
web, log = 'https://127.0.0.1:48524', work / 'host.log'
with log.open('wb') as out:
    host = start_host('/test-host', work, 48523, out)
    try:
        run = load_manifest(work / 'run-manifest.json')
        assert run['host_pid'] == host.pid and run['host_started_unix_ms'] == probe_process_started_unix_ms(host.pid)
        wait_ready(host, web + '/api/csrf-token', log)
        pin = f'{secrets.randbelow(10000):04}'
        with subprocess.Popen(['/test-client', '--ignored', '--exact', 'linux::desktop', '--nocapture'],
                              env=dict(os.environ, RL_WORK_PIN=pin), stdin=subprocess.PIPE) as client:
            owner = approve(48523, pin, threading.Event(), [])
            for _ in range(100):
                reply = owner.get(web + '/api/workstations', timeout=5).json()
                access = reply['access']
                if reply['setup_state'] == 'ready' and access['devices']:
                    break
                time.sleep(.1)
            else:
                raise RuntimeError(reply['setup_message'])
            device, = access['devices']
            owner.post(web + '/api/workstations', timeout=5, json=dict(
                op='grant', expected_revision=access['revision'], id=device['id'],
                grant=dict(device['grant'], view=True, control=True))).raise_for_status()
            client.stdin.write(b'granted\n')
            client.stdin.close()
            # The warning goes with Work, so look while it is open.
            shown, until = '', time.monotonic() + 60
            while client.poll() is None and time.monotonic() < until:
                warned = [w['message'] for w in owner.get(web + '/api/metadata', timeout=5).json()['warnings']
                          if w['code'] == 'work_encoder']
                shown = ''.join(warned) or shown
                time.sleep(.5)
            print('the console said:', shown or 'nothing about the graphics card')
            if client.poll() is None:
                client.kill()
                raise SystemExit('the client takes too long')
            if client.returncode:
                raise SystemExit(client.returncode)
            # Where a card is missing or refuses, the console has to say so, and only there.
            assert bool(shown) == (os.getenv('RL_WORK_TROUBLE') == '1'), shown
    finally:
        host.terminate()
        host.wait(timeout=15)
