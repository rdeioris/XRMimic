# Testing XR apps with XRMimic (a guide for Claude, or anyone automating tests)

XRMimic is an OpenXR runtime that simulates a headset: an OpenXR app (Unreal,
Unity, Godot, your own engine) or a WebXR page in Chrome runs on it as it
would on a Quest, with no headset. A test script, written in
[Rhai](https://rhai.rs), runs **inside the runtime**. It moves the user's head
and controllers frame by frame, presses buttons, reads the pixels the app drew,
and checks what the app did. A run ends with pass or fail and a JSON report.
The whole run is headless and needs no clicks on the desktop.

The package's `test\` folder has (in a checkout: `tools\test`, with the suite in `tests\scripts`):

| File | What it is |
| --- | --- |
| `xrmimic-test.py` | runs one script against an app or a page and prints PASS / FAIL (Python 3.9+, standard library only) |
| `webxr_chrome.py` | the Chrome driver `xrmimic-test.py` uses (DevTools protocol, no Selenium or node) |
| `examples\*.rhai` | small scripts that work on any app: `smoke`, `look-around`, `controllers` |
| `reference\*.rhai` | XRMimic's own test suite, one feature per script: the best place to look up how a function is used. They run on XRMimic's own probe apps (`lib\probe.rhai` reads its coloured cells, `lib\webprobe.rhai` a probe page), so read them; don't run them on your app |

## Telling Claude Code about it

Put this in your project's `CLAUDE.md` (change the path to where you
unzipped XRMimic):

```markdown
## VR testing
XRMimic (a simulated OpenXR headset) is in C:\Tools\XRMimic. To test the app in VR,
read C:\Tools\XRMimic\TESTING.md first, then write Rhai scripts in tests\xr\ and run
them with `python C:\Tools\XRMimic\test\xrmimic-test.py app|web <script> ...`.
Never change the system's OpenXR runtime; never kill processes by name.
```

## If you are Claude: the rules

1. **Never change the system's OpenXR runtime.** Don't run
   `xrmimic-select.exe --set`, don't edit `HKLM\SOFTWARE\Khronos\OpenXR`.
   `xrmimic-test.py` uses `XR_RUNTIME_JSON` for the one process it starts, so
   nothing system-wide changes. If the user wants XRMimic as the system
   runtime, they run the selector themselves.
2. **No synthetic input on the desktop.** Don't send clicks, keystrokes or
   SendKeys. Everything is driven from the script: head, controllers, keys of
   the headset window and the Chrome session start, which uses a DevTools user
   gesture. Runs are headless by default. Pass `--window` only when the user
   wants to watch.
3. **End only the processes you started, by their PID.** Never use
   `taskkill /IM chrome.exe` or `Stop-Process -Name`: the user's own Chrome or
   editor would die with it. `xrmimic-test.py` already ends what it started.
4. **Trust the exit code, then look at the pictures.** It says pass or fail.
   `report.json` has the checks, but not whether the app crashed or hung after
   them. A `capture()` PNG shows what the app really drew. Open it when a check
   fails, or when the user asks what something looks like.
5. **Scripts are deterministic:** the same script on the same build gives the
   same frames. A flaky result is a real finding (a race in the app, or a
   check that is too tight), not noise to retry away.

## Running a test

```powershell
cd <XRMimic package>\test

# A native OpenXR app (the exe, then its own arguments, after --)
python xrmimic-test.py app examples\smoke.rhai -- "C:\Builds\MyGame\MyGame.exe"
python xrmimic-test.py app examples\smoke.rhai -- "C:\UE\Engine\Binaries\Win64\UnrealEditor.exe" "C:\Proj\My.uproject" -game -vr -d3d11

# On Linux, a Windows app through Wine or Proton (XRMIMIC_BIN: the folder of xrmimic_runtime.dll)
XRMIMIC_BIN=~/XRMimic python3 xrmimic-test.py app examples/smoke.rhai --wine -- proton run ~/MyGame/MyGame.exe

# A WebXR page: a URL already served, or a folder this tool serves on localhost
python xrmimic-test.py web examples\smoke.rhai http://localhost:5173/
python xrmimic-test.py web examples\smoke.rhai index.html --serve C:\src\my-webxr-app\dist
```

The output is short:

```
PASS  3 checks, 0 failed, 60 frames, 769 ms
  log: eye 1832x1920, profile /interaction_profiles/oculus/touch_controller
  output: C:\...\xrmimic-out\smoke
```

or, for a failure, each failed check with the frame it happened on:

```
FAIL  5 checks, 1 failed, 140 frames, 2210 ms
  frame 96: the menu opens on the menu button: [12, 12, 14, 255]
  output: C:\...\xrmimic-out\menu
```

**Exit code:** `0` passed, `1` failed, and `2` the run never got a report. A
`1` means that a check failed, the script had an error or checked nothing (no
`expect` or `require` ran), or the app crashed or did not quit within 15 s
after the script; the lines under `FAIL` say which. A `2` means the app did
not start a session, Chrome was not found, or the run timed out. Read the logs
in the output folder.

**The output folder** is `--out`, by default `xrmimic-out\<script name>` next
to the script. It holds:
- the script, with any `lib\` folder that sits beside it (imports resolve
  from here);
- `report.json`;
- the PNGs the script captured;
- `xrmimic.log`, the runtime's log, which shows the app's OpenXR calls going
  wrong;
- `app.out`, the app's stdout and stderr;
- for a page: `server.log`, `chrome.log`, and `page.json` with `--page-state`.

**Options**

| Option | Does |
| --- | --- |
| `--device preset=index` | start as another headset: `quest2` (default), `quest3`, `questpro`, `index`, `vivepro2`, `reverbg2`, `varjoxr4` |
| `--device ipd_mm=70` | any device setting (repeatable) |
| `--env NAME=VALUE` | more environment for the app (repeatable) |
| `--timeout 300` | seconds for the whole run (default 180; a big Unreal project's first start can take longer) |
| `--window` | show the headset window (and Chrome) while it runs |
| `app --server` | run the headset in `xrmimic-server` instead of inside the app's process (what Chrome always uses) |
| `app --wine` | Linux: the app is a Windows program started through Wine or Proton; the runtime is the Windows DLL |
| `app --cwd DIR` | the app's working folder |
| `web --enter "JS"` | JS that starts the XR session and returns true (default: click the button whose text says Enter VR / Start VR / VR) |
| `web --hand-tracking` | grant WebXR's hand-tracking permission (the page must also ask for the `hand-tracking` feature) |
| `web --page-expect "JS"` | after the script, this must be true in the page, e.g. `window.game.score > 0` (repeatable) |
| `web --page-state "JS"` | save that value of the page as `page.json` |
| `web --chrome PATH` | another Chrome (default: `CHROME`, then the usual install) |

### How a page's session starts

Chrome only starts an immersive session from a user gesture. The tool runs
`--enter` in the page through Chrome's DevTools protocol, with
`userGesture: true`. That counts as a click inside the page, with no input
on the desktop. If the page has no button labelled "Enter VR", give the tool
the expression your page uses:

```powershell
python xrmimic-test.py web t.rhai http://localhost:5173/ --enter "document.querySelector('#play-vr').click(), true"
python xrmimic-test.py web t.rhai http://localhost:5173/ --enter "window.app.enterVR().then(() => true)"
```

It keeps trying for 30 s (`--enter-timeout`), so a page that builds its
button late still works. Chrome is headless, with a profile of its own, and
is granted the `vr` permission up front, so it never prompts.

## Writing a script

A script is a list of steps. The runtime holds the app's frames while the
script runs, and `frames(n)` lets exactly `n` through. Nothing happens
between steps, so a check never races the app.

```rhai
// The menu opens when the left menu button is pressed.
require(wait_state("FOCUSED", 30000), "the session reaches FOCUSED");
frames(30);                                   // let the scene settle (loading, fades)
capture("before.png");

controller("left", #{menu: true});            // hold the menu button
frames(3);
release("left");
frames(20);                                   // the menu's open animation
capture("menu.png");

let p = pixel("left", 916, 960);              // the middle of the left eye
expect(p[0] > 200 && p[1] > 200, "the menu's white panel is in front of the user: " + p);
```

- `require(cond, msg)` ends the script if it fails. Use it for preconditions,
  such as the session starting.
- `expect(cond, msg)` records the check and goes on. Put the values in the
  message (`+ p`), so a failure says what was there.
- Comments are `//`. Numbers are 32-bit floats. Maps are `#{key: value}` and
  arrays `[a, b]`. `let` declares a variable. `if`, `for x in array` and
  `fn name(a) { ... }` work as you'd expect.
- `import "lib/helpers" as h;` loads `lib\helpers.rhai` (beside the script)
  as `h::function()`.

### Coordinates and units

- **STAGE space:** metres, `+y` up, `-z` ahead at the start, `+x` right. The
  head starts at about `[0, 1.6, 0]`, from the device's eye height.
- **Yaw and pitch** are radians. Positive yaw turns left, and positive pitch
  looks up.
- **Orientations** are quaternions `[x, y, z, w]`. `[0, 0, 0, 1]` faces
  straight ahead.
- **Eye pixels** are counted in one eye's image: `(0, 0)` is the top left and
  `eye_size()` is `[width, height]`. Quest 2 is 1832 x 1920 per eye. The eye
  is `"left"`/`"right"` or `0`/`1`.
- **Time** is frames. The default display rate is 90 Hz, so 90 frames is one
  second of the app's time, however long it takes in real time.

### Functions

**The session and the clock**

| Function | Does |
| --- | --- |
| `wait_state("FOCUSED", ms)` | lets frames through one at a time until the session is in that state; returns true, or false once the time is up. For the app's next session, give it clearly more than 5000. States: `IDLE READY SYNCHRONIZED VISIBLE FOCUSED STOPPING LOSS_PENDING EXITING` |
| `frames(n)` | lets `n` frames through and waits until the app has ended them |
| `frame()` | the frames the app has ended so far |
| `states()` | every state the session went through |
| `realtime()`, `stepped()` | hand the clock back (frames run at the display rate), and take it again |
| `sleep(ms)` | wait in wall-clock time (frames don't move while the clock is held) |
| `fps()` | frames per wall-clock second since the last `fps()`; use it inside `realtime()` |
| `close()` | close the headset: the session goes STOPPING, then EXITING, and the app should quit |

**The user**

| Function | Does |
| --- | --- |
| `head(#{position: [x, y, z], yaw: r, pitch: r})` | put the head there at once (any subset) |
| `turn(#{yaw: r, pitch: r}, n)` | turn the head by that much, evenly over `n` frames |
| `walk([dx, dy, dz], n)` | move the head by that much (STAGE metres), over `n` frames |
| `eyes(#{yaw: r, pitch: r})` | where the eyes look, relative to the head (`XR_EXT_eye_gaze_interaction`); `eyes(#{tracked: false})` loses the gaze until `tracked: true` |
| `presence(false)` | take the headset off: the session goes VISIBLE (WebXR: `visible-blurred`), actions read inactive and action spaces are not located. `presence(true)` puts it back |
| `session("IDLE")` | hold the session at most at that state: `VISIBLE` (no focus), `SYNCHRONIZED` (hidden), `IDLE` (standby: it stops, and is READY again only when lifted), `LOSS_PENDING`. `session("FOCUSED")` lifts it. `session("RESTART")` stops a running session and makes it READY again as soon as the app has ended it (an error with `--server`). The state changes at once (with `--server`, at the app's next `xrPollEvent`): wait for the last state, not for one on the way |
| `recenter()` | recenter as from the headset's menu: the app is told, and a frame later LOCAL starts under the head (`frames(2)` shows it); `recenter(#{stage: true})` moves STAGE too |
| `set_user(#{...})` | set everything exactly (what recordings write) |

**Controllers and hands**

| Function | Does |
| --- | --- |
| `controller("right", #{trigger: 1.0})` | hold inputs. They add to what is held and stay until released. Inputs: `trigger`, `squeeze` (`grip`), `thumbstick: [x, y]` (`stick`; +y forward), `a`/`x` (`button_lower`), `b`/`y` (`button_upper`), `menu`, `trackpad: [x, y]`; touches and clicks `trigger_touch`, `thumbstick_touch`, `thumbstick_click`, `button_lower_touch`, `button_upper_touch`, `thumbrest_touch`, `trackpad_touch`, `trackpad_click`; Index forces `squeeze_force`, `trackpad_force` (0..1; `()` hands them back to the grip and the pad's click); tracked hands: `curls: [5 values 0..1]`; tracking: `hand_hidden: true` (out of view: the poses are lost, a controller's buttons still work), `disconnected: true` (switched off: no poses, inputs, haptics or profile) |
| `release("right")` | let go of everything held on that hand |
| `put("right", #{position: [x, y, z], orientation: [x, y, z, w]})` | put the controller at that aim pose (STAGE) and hold it there, e.g. to point at a button |
| `put("right", ())` | give it back to the head (it follows the head again) |
| `hands(true)` | put the controllers down and use tracked hands (`XR_EXT_hand_tracking`); a pinch is the trigger. `hands(false)` picks them up again |
| `haptics("right")` | that hand's vibrations: `count` and `stops` (totals), `amplitude` now, `last` (`duration_ns` as sent, `played_ns`: how long it has played, `time_ns`), `history` (the last 512, stops included, each with `seq` and `time_ns` on the stepped clock) |
| `profile()` | the interaction profile the app's bindings chose, e.g. `/interaction_profiles/oculus/touch_controller` |
| `dpad("right")` | that hand's dpad bindings (`XR_EXT_dpad_binding`) |

**The device and the window**

| Function | Does |
| --- | --- |
| `device("index")` | switch to a headset preset. FOV and IPD change at once; the new resolution is reported at once, but an app usually reads it only at its next session; refresh rate and controllers change at the next session (the report's log says so). To test an app on another headset, start it with `--device preset=index` |
| `device("ipd_mm=70")`, `device(#{eye_width: 1600})` | device settings (a bad key is an error that names it). `headset=0`: no headset, `xrGetSystem` fails; `right_fov_left`, `left_eye_yaw` and so on make the eyes unlike (README, Device tab) |
| `key("w", true)`, `press("h")`, `release_keys()` | the headset window's keys, as if typed on it |
| `drag("look", dx, dy)`, `wheel(n)` | a mouse drag (`look`, `pan`, `hand`, `hand_turn`) or wheel notches on the window |
| `views(#{depth: true})`, `window(#{panel: true, tab: "calls"})` | what the window shows |

**Reading what the app did**

| Function | Does |
| --- | --- |
| `pixel(eye, x, y)` | `[r, g, b, a]` (0..255) of the app's last frame; an error when that frame shows nothing (no projection layer) |
| `eye_size()` | `[width, height]` of one eye |
| `capture("name.png")` | both eyes side by side, into the output folder |
| `capture_window("w.png")`, `window_pixel(x, y)`, `window_size()` | the headset window's picture (headless on Windows it still exists, hidden) |
| `state()` | everything the runtime knows, as a map: `state().session.user.head.position`, `state().session.user.yaw`, `state().session.profile`, `state().session.frame`, `state().device.preset`, controllers' poses and inputs |
| `called("xrLocateHandJointsEXT")` | how many times the app called that OpenXR function (native apps, without `--server`) |
| `calls("xrEndFrame", 5)` | the last 5 such calls, with `args` and `result` (layers submitted, poses asked for ...) |

**Checks and output**

| Function | Does |
| --- | --- |
| `expect(cond, "msg")` | a check: recorded, and the script goes on |
| `require(cond, "msg")` | a check that ends the script when it fails |
| `near(a, b, tol)` | numbers, or arrays of numbers, within `tol` |
| `log(msg)`, `print(msg)` | a line in the report (`xrmimic-test.py` shows the last 20) |
| `on("state", \|s\| ...)`, `on("haptic", \|h\| ...)`, `on("frame", \|f\| ...)` | called when the session's state changes, on a vibration, and on each frame |
| `record("rec.rhai")` ... `record_stop()` | record the user while the script runs (rarely useful in a script; see Recordings) |

### Patterns that work

**Wait for the app, not for time.** After `wait_state("FOCUSED", ...)` an app
may still be loading or fading in. Give it frames (`frames(60)`). Better
still, wait for what you'll check: poll a pixel with a bound.

```rhai
fn wait_for_pixel(eye, x, y, test, max_frames) {
    for i in 0..max_frames {
        // (No picture while the app shows nothing.)
        try { if test.call(pixel(eye, x, y)) { return true; } } catch {}
        frames(1);
    }
    false
}
require(wait_for_pixel("left", 916, 960, |p| p[0] > 200, 600), "the title screen shows");
```

**Find where things are.** Capture once and open the PNG to pick
coordinates. The left eye is the left half of the capture, at the eye's own
size. Check small patches rather than single pixels when the app uses MSAA
or TAA. Compare colours with a tolerance (`near(p, [255, 255, 255, 255], 30)`),
not exactly: the GPU, the driver and the format can shift values by a few.

**Point at something.** Put the controller where its ray hits the target,
then pull the trigger:

```rhai
put("right", #{position: [0.15, 1.35, -0.25], orientation: [0.0, 0.0, 0.0, 1.0]});  // pointing straight ahead
frames(3);
controller("right", #{trigger: 1.0}); frames(3); release("right"); frames(10);
```

To aim at a point, turn the orientation: a yaw `a` (left positive) is
`[0, sin(a/2), 0, cos(a/2)]`. For a pitch `b` (up positive) the quaternion
is `[sin(b/2), 0, 0, cos(b/2)]`.

**Move with the stick** the way the app does locomotion:
`controller("left", #{stick: [0.0, 1.0]}); frames(90); release("left");`.
Then check where the app put the user: its view changes in `pixel()`, and
the runtime's head does not move, because locomotion is the app's.

**Native apps can be checked from their OpenXR calls.**
`called("xrSyncActions") > 0` shows the app reads input.
`calls("xrEndFrame", 1)[0].args` shows the layers it submitted. Use these when
pixels are awkward.

**Pages can be checked from their own state.** `--page-expect` checks JS
values once the script ends:

```powershell
python xrmimic-test.py web shoot.rhai http://localhost:5173/ --page-expect "window.game.hits === 3" --page-state "window.game"
```

**Keep pictures as references.** The frames are deterministic, so a capture
from a known-good build can be compared byte for byte, or with a tolerance
across GPUs, against a new one. Compare with a small Python/PIL script, or
look at them.

**One feature per script.** A short script that fails tells you what broke. A
long one can't. Group them in a folder with a shared `lib\`.

## What WebXR in Chrome gives a page (and doesn't)

Chrome 158 on Windows, measured with XRMimic:
- **Controllers:** Quest 2's Touch controllers are `oculus-touch-v3` with the
  `xr-standard` mapping:
  - buttons: `[0]` trigger, `[1]` squeeze, `[2]` empty, `[3]` thumbstick
    click, `[4]` A/X, `[5]` B/Y, `[6]` thumbrest touch;
  - axes: `[2]`/`[3]` thumbstick, with y pointing **down** (stick forward is
    a negative `axes[3]`).
- **Events and poses:** `select` comes from the trigger and `squeeze` from
  the grip; viewer, grip and target-ray poses are all there.
- **Headset off** (`presence(false)`): the session goes `visible-blurred`,
  with no input sources.
- **Hand tracking:** with `--hand-tracking` and the feature requested,
  `XRHand` has 25 joints and a pinch selects.
- **Not available:**
  - haptics: there is no `hapticActuators` or `vibrationActuator`, and
    `haptics()` stays at 0;
  - the `layers` feature (never granted; pages fall back to XRWebGLLayer);
  - the left menu button, which belongs to Chrome: pressing it ends the
    session.
- **A device change**, such as `device("index")`, gives a page new
  controllers only at its next session. Pass `--device preset=index` instead,
  so the page starts as an Index.

## Recordings

A person can play the app in the headset window (run with `--window`, or open
any app on XRMimic) and press **Record** (or F9). Stopping saves what they did
as a script: `set_user(...)` lines between `frames(n)` lines. Replaying it
gives the same frames. To turn a recording into a test, add `expect` and
`capture` lines at the moments that matter. Recordings go to
`Documents\XRMimic` unless `XRMIMIC_RECORD_DIR` says otherwise.

## When something goes wrong

| Symptom | Look at |
| --- | --- |
| exit 2, "no report" | the app never created an OpenXR session. Check `app.out` and `xrmimic.log`. Does the app use OpenXR at all, and does it need a flag such as `-vr`? An Unreal project needs the OpenXR plugin enabled |
| `wait_state("FOCUSED")` false | `state().session.states` in a `log()` shows where it got to. Some apps wait for input, a menu choice, or a loading screen first |
| a pixel check fails | open the PNG in the output folder. Most often the coordinates are off, or the app hadn't finished a fade: add `frames()` |
| the web run says it could not enter VR | the page has no "Enter VR" button the default can find: pass `--enter` |
| "the app did not quit after the script" | the headset closes at the end, and the app has 15 s to leave VR and quit. It hung in its shutdown, or goes on without VR: make it quit when its session is `EXITING` |
| times out | a long first start (shader compiles): raise `--timeout`. Or the app is waiting for something only a person would do |
| a check passes alone but fails in a sequence | inputs held by `controller()` stay held until `release()`. A script that forgets to release leaks into the next step |

The full runtime documentation, including every window control, the HTTP
control API and the device settings, is in `README.md` in the package's
top folder.
