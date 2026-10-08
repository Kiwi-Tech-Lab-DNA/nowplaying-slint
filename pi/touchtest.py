#!/usr/bin/env python3
# Touch-navigation test on the Pi: clones the panel as a uinput MT touchscreen, launches the app,
# taps/swipes through the kiosk's navigation and SIGUSR1-snapshots each step into shots/.
# Run as root with np-slint stopped (pi/locked.sh):  python3 touchtest.py /usr/local/bin/nowplaying-slint --config /etc/nowplaying/config.json
import os, signal, subprocess, sys, time
from evdev import UInput, AbsInfo, ecodes as e

ax = lambda mx: AbsInfo(0, 0, mx, 0, 0, 0)
ui = UInput({e.EV_KEY: [e.BTN_TOUCH], e.EV_ABS: [
    (e.ABS_X, ax(800)), (e.ABS_Y, ax(480)), (e.ABS_MT_SLOT, ax(4)), (e.ABS_MT_TRACKING_ID, ax(65535)),
    (e.ABS_MT_POSITION_X, ax(800)), (e.ABS_MT_POSITION_Y, ax(480))]},
    name='np-touchtest', input_props=[e.INPUT_PROP_DIRECT])
tid = 0

def touch(points, dt=0.016):
    """press at points[0], move through the rest, release"""
    global tid
    tid += 1
    for i, (x, y) in enumerate(points):
        if i == 0:
            ui.write(e.EV_ABS, e.ABS_MT_SLOT, 0); ui.write(e.EV_ABS, e.ABS_MT_TRACKING_ID, tid)
            ui.write(e.EV_KEY, e.BTN_TOUCH, 1)
        for c, v in ((e.ABS_MT_POSITION_X, x), (e.ABS_MT_POSITION_Y, y), (e.ABS_X, x), (e.ABS_Y, y)):
            ui.write(e.EV_ABS, c, v)
        ui.syn(); time.sleep(dt)
    ui.write(e.EV_ABS, e.ABS_MT_TRACKING_ID, -1); ui.write(e.EV_KEY, e.BTN_TOUCH, 0); ui.syn()

def swipe(x0, x1, y=240, n=12):
    touch([(x0 + (x1 - x0) * i // n, y) for i in range(n + 1)])

time.sleep(1)  # let udev see the device before libinput enumerates
os.makedirs('shots', exist_ok=True)
app = subprocess.Popen(sys.argv[1:] or ['./nowplaying-slint'], env={**os.environ, 'NP_FPS': '1'}, stderr=open('shots/touch.log', 'w'))
time.sleep(6)
def drag(x, y0, y1, n=12):
    touch([(x, y0 + (y1 - y0) * i // n) for i in range(n + 1)])

steps = [('start', None),
         ('tap RECENTLY tab', lambda: touch([(330, 25)])),
         ('swipe left -> page 2', lambda: swipe(600, 250)),
         ('swipe right -> page 1', lambda: swipe(250, 600)),
         ('tap first tile -> album', lambda: (touch([(142, 141)]), time.sleep(2))),
         ('drag tracklist up', lambda: drag(600, 400, 150)),
         ('tap back -> recently', lambda: touch([(100, 35)])),
         ('tap strip -> NOW', lambda: touch([(400, 450)])),
         ('tap RE-CHECK (when playing)', lambda: touch([(400, 435)])),
         ('tap RECENTLY, then NOW tab', lambda: (touch([(330, 25)]), time.sleep(0.5), touch([(110, 25)]))),
         # Builder: grab on, row taps preview, SAVE lands as the next slot, x deletes it again, leaving releases
         ('tap BUILDER tab', lambda: touch([(525, 25)])),
         ('tap panel row 3', lambda: touch([(140, 233)])),
         ('tap STRIP header, drag strip up, tap a row', lambda: (touch([(430, 78)]), drag(430, 400, 150), time.sleep(0.5), touch([(430, 279)]))),
         ('tap SAVE', lambda: (touch([(690, 452)]), time.sleep(3))),
         ('tap preset row 1 -> both pickers', lambda: touch([(660, 141)])),
         ('tap x on preset row 2 -> delete', lambda: (touch([(766, 187)]), time.sleep(2))),
         ('tap NOW tab -> release', lambda: touch([(110, 25)]))]
for name, act in steps:
    if act: act()
    time.sleep(0.4 if 'RE-CHECK' in name else 1.2)
    app.send_signal(signal.SIGUSR1); time.sleep(0.6)
    print(name, max((f for f in os.listdir('shots') if f[0].isdigit()), key=lambda f: int(f[:-4])))
app.terminate(); app.wait(); ui.close()
