#!/usr/bin/env python3
# Touch-navigation test on the Pi: clones the panel as a uinput MT touchscreen, launches the app,
# taps/swipes through the kiosk's navigation and SIGUSR1-snapshots each step into shots/.
# Run as root from ~/poc/slint with the kiosk stopped.
import os, signal, subprocess, time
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
app = subprocess.Popen(['./nowplaying-slint'], env={**os.environ, 'NP_FPS': '1'}, stderr=open('shots/touch.log', 'w'))
time.sleep(6)
steps = [('start', None),
         ('tap RECENTLY tab', lambda: touch([(330, 25)])),
         ('swipe left -> page 2', lambda: swipe(600, 250)),
         ('swipe right -> page 1', lambda: swipe(250, 600)),
         ('tap strip -> NOW', lambda: touch([(400, 450)])),
         ('tap RECENTLY, then NOW tab', lambda: (touch([(330, 25)]), time.sleep(0.5), touch([(110, 25)])))]
for name, act in steps:
    if act: act()
    time.sleep(1.2)
    app.send_signal(signal.SIGUSR1); time.sleep(0.6)
    print(name, max((f for f in os.listdir('shots') if f[0].isdigit()), key=lambda f: int(f[:-4])))
app.terminate(); app.wait(); ui.close()
