<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/xrmimic-logo-dark.svg">
    <img alt="XRMimic" src="assets/logo/xrmimic-logo-light.svg" width="460">
  </picture>
</p>

# XRMimic

An OpenXR runtime that simulates a headset in a desktop window. You can run and
test OpenXR apps and WebXR pages without a headset: engines such as Unreal
(tested with 5.8 on D3D11, D3D12 and Vulkan), your own engine, or desktop
Chrome's `immersive-vr`.

Apps render into XRMimic's swapchains as they would for a real headset. The
headset window shows both eyes side by side, and the mouse, keyboard or a
gamepad move the head and drive the controllers.

**What it does**
- **Graphics:** D3D11, D3D12, Vulkan (`XR_KHR_vulkan_enable` and `enable2`)
  and OpenGL apps on Windows; Vulkan on Linux (Wayland or X11, or headless).
- **Headsets:** Quest 2 (the default), Quest 3, Quest Pro, Valve Index, Vive
  Pro 2, Reverb G2 and Varjo XR-4 presets. Each sets the resolution, field of
  view, IPD, refresh rate and controllers, and every value can be edited in the
  Device tab.
- **Input:** controllers driven from the mouse, keyboard or a gamepad; tracked
  hands posed from curls and a pinch; eye gaze; palm poses; taking the headset
  off and putting it back on (user presence).
- **Passthrough:** opaque, alpha-blend and additive blend modes over a webcam,
  a looping video file or a simulated room.
- **Composition:** projection, quad, cylinder, equirect and cube layers, depth,
  colour scale and bias, the visibility mask, and Varjo quad views.
- **One switch for the whole system:** `xrmimic-select.exe` makes XRMimic the
  system's OpenXR runtime and switches back again
  (see [Install](#install-windows-package)).
- **Tests:**
  - an HTTP control API;
  - [test scripts](#test-scripts-and-recordings) that run inside the runtime on
    a frame-stepped clock and return pass or fail;
  - recordings of what you did in the headset window, replayable frame for
    frame;
  - a trace of every OpenXR call in the Calls tab.

**OpenXR extensions**

| Area | Extensions |
| --- | --- |
| Graphics | `XR_KHR_D3D11_enable`, `XR_KHR_D3D12_enable`, `XR_KHR_vulkan_enable`, `XR_KHR_vulkan_enable2`, `XR_KHR_vulkan_swapchain_format_list`, `XR_KHR_opengl_enable` |
| Time and sandbox | `XR_KHR_win32_convert_performance_counter_time`, `XR_KHR_convert_timespec_time` (Linux), `XR_EXT_win32_appcontainer_compatible` |
| Spaces and views | `XR_EXT_local_floor`, `XR_MSFT_unbounded_reference_space`, `XR_KHR_visibility_mask`, `XR_EPIC_view_configuration_fov`, `XR_VARJO_quad_views` |
| Layers | `XR_KHR_composition_layer_cylinder`, `XR_KHR_composition_layer_equirect`, `XR_KHR_composition_layer_equirect2`, `XR_KHR_composition_layer_cube`, `XR_KHR_composition_layer_depth`, `XR_FB_composition_layer_depth_test`, `XR_KHR_composition_layer_color_scale_bias`, `XR_EXT_composition_layer_inverted_alpha` |
| Input | `XR_EXT_hand_tracking`, `XR_EXT_hand_interaction`, `XR_MSFT_hand_interaction`, `XR_EXT_eye_gaze_interaction`, `XR_EXT_palm_pose`, `XR_EXT_user_presence`, `XR_EXT_dpad_binding`, `XR_KHR_binding_modification`, `XR_EXT_active_action_set_priority`, `XR_META_touch_controller_plus`, `XR_FB_touch_controller_pro`, `XR_EXT_hp_mixed_reality_controller` |
| Audio | `XR_OCULUS_audio_device_guid` |

The optional ones can be switched off in the Device tab, to test how an app
behaves without them.

## Install (Windows package)

Unzip `XRMimic-<version>-windows-x64.zip` anywhere you will keep it, then:

1. Run `xrmimic-select.exe` and click **Use XRMimic** (Windows asks for
   administrator approval once). **What next** then offers the demo and a WebXR
   test page.
2. Start any OpenXR app (Unreal, Unity, Godot, `xrmimic-demo.exe`) or open a
   WebXR page in Chrome: it runs on XRMimic, with no scripts or environment
   variables.
3. Run `xrmimic-select.exe` again to switch back: pick your headset's runtime,
   or click **Restore**, which names the one you had.

The selector makes XRMimic the system's OpenXR runtime (`ActiveRuntime` under
`HKLM\SOFTWARE\Khronos\OpenXR\1`), so every app uses it until you switch back.
It also lets Chrome's sandbox read the package's folder (`ALL APPLICATION
PACKAGES`, read and execute), which WebXR in Chrome needs. It lists the runtimes
from `AvailableRuntimes` (both registry views), SteamVR and the `xrmimic.json`
beside it; a runtime whose DLL is missing is shown but cannot be made active.
From a script: `xrmimic-select.exe --list`, `--set <manifest>` (it asks for
approval itself) and `--restore`. Before you delete the folder, run `--unset`:
it takes XRMimic off the system, and when XRMimic is the active runtime, makes
the one before it active again.

**Only for one app.** To leave the system's runtime alone, the package's
scripts run a single app on XRMimic through `XR_RUNTIME_JSON`, from that
folder in PowerShell:

```powershell
.\xrmimic-chrome.ps1 -Minimal                         # a separate Chrome with WebXR on XRMimic, the minimal app
.\xrmimic-run.ps1 "C:\Path\To\Game.exe" -vr -d3d11    # any OpenXR app, on XRMimic for that run only
```

Or set `XR_RUNTIME_JSON` to the package's `xrmimic.json` in the environment an
app starts from. If PowerShell refuses the scripts, run
`Set-ExecutionPolicy -Scope CurrentUser RemoteSigned` once.
`tools\package.ps1` builds the package from a checkout (it needs Python).

**Testing your app.** The package's `test\xrmimic-test.py` runs an OpenXR app,
or a WebXR page in Chrome, under a test script and prints PASS or FAIL. It is
headless and changes nothing system-wide:

```powershell
python test\xrmimic-test.py app test\examples\smoke.rhai -- "C:\Path\To\Game.exe"
python test\xrmimic-test.py web test\examples\smoke.rhai http://localhost:5173/
```

[TESTING.md](tools/test/TESTING.md) (`TESTING.md` in the package) explains how
to write scripts and look at results. It is written so that an AI coding
agent such as Claude Code can test an app with it.

## Build

Needs Rust (`rust-toolchain.toml` names the version; rustup fetches it) and
Windows 10/11 or Server 2022 with a D3D11 GPU. A virtual machine or a hosted CI
runner without one works too: `xrGetD3D11GraphicsRequirementsKHR` names the first
hardware adapter, or, when there is none, the first adapter Windows lists (its
software one). Set `XRMIMIC_WINDOW=off` there, so that only the app draws.

```powershell
cargo build --release --locked
```

This builds `target\release\xrmimic_runtime.dll` (the runtime),
`target\release\xrmimic-select.exe` (the runtime selector) and
`target\release\xrmimic-launch.exe` (a helper the launcher starts).

**On Linux, for Windows** (a Proton prefix, say): `tools/linux/package-windows.sh`
cross-builds the DLL, the selector, the helper and the server into
`target/package/XRMimic-windows-x64-gnu`, with a manifest beside them.
`tools/linux/Containerfile` has the tools it needs:

```sh
podman build -t xrmimic-build tools/linux
podman run --rm --security-opt label=disable -v "$PWD:/src" -w /src xrmimic-build sh tools/linux/package-windows.sh
```

The test runner starts a Windows app on it through Wine or Proton with
`app --wine` and `XRMIMIC_BIN=<that folder>`; see
[TESTING.md](tools/test/TESTING.md).

**What a build downloads.** The crates in `Cargo.lock`, compushady at the one
commit the `Cargo.toml` files name, and the shader compiler (DXC) that
compushady's build script fetches and checks by its SHA-256. On x86_64
Linux `tools/linux/package-windows.sh` fetches Microsoft's own build of it
instead, checked the same way. To keep building
should any of them go away, keep a copy: `cargo vendor` for the crates,
compushady included, and the DXC libraries from the `.compushady-dxc` folder
under `target/release`, which an offline build takes from where
`COMPUSHADY_DXC_PATH` says.

## Run

```powershell
.\xrmimic-chrome.ps1                                  # the XRMimic test page
.\xrmimic-chrome.ps1 -Minimal                         # the minimal WebXR app
.\xrmimic-chrome.ps1 -Url "http://localhost:8092/"    # any WebXR page
```

`tools/webxr-minimal/index.html` is the smallest useful WebXR app, in one
file with plain WebGL 2 and no libraries. It draws a floor grid and a ring of
cubes around you, and your controllers as boxes; a trigger turns the cube that
controller points at white. Read it as a starting point for your own pages.

The launcher starts Chrome on its own profile (`%LOCALAPPDATA%\xrmimic\chrome-profile`)
with `XR_RUNTIME_JSON` pointing at a fresh copy of the runtime, so only that
Chrome uses XRMimic and nothing system-wide changes. Press the page's Enter VR
button and allow VR once; the **XRMimic** window opens.

### Test page

Without `-Url` the launcher opens XRMimic's own WebXR client (`tools/testpage`),
served on http://localhost:8771/ by `xrmimic-launch serve` until that Chrome
exits. It requests the optional features you tick (`local-floor`,
`bounded-floor`, `unbounded`, `layers`, `hand-tracking`, `anchors`, `hit-test`,
`plane-detection`, `secondary-views`), draws a small scene with the
controllers, and shows which features the session got, the headset as WebXR
sees it, live controller state, and a quad layer when `layers` is granted.
`window.testpage` holds the same for scripts.

Close the XRMimic Chrome before launching again: a second launch on the same
profile would be handed to the running one, which keeps its old runtime.

## Controls (headset window)

| Input | Does |
| --- | --- |
| Left drag | look around (the cursor stays visible) |
| Right drag | pan: the view follows the cursor, the head moves in its view plane |
| Wheel | zoom: the head moves forward / back along its gaze |
| W A S D | walk; Shift runs |
| Q / E | down / up |
| ← / → | turn |
| Tab | switch which controller the keys drive (lit on the **L R** pill under the view and in the Input tab) |
| F | trigger of that controller |
| G | grip |
| I J K L | thumbstick |
| 1 / 2 | A/X, B/Y |
| 3 / M | thumbstick click, menu |
| Ctrl + left drag | move that controller in the view plane (it stays where you put it) |
| Ctrl + wheel | move it nearer / further along the gaze |
| Ctrl + right drag | turn it: left / right about the vertical, tilt up / down |
| R | that controller follows the head again |
| P | take the headset off / put it back on (as the headset button in the bar) |
| F9 | start / stop recording the user (as **Record** in the bar; see [Test scripts and recordings](#test-scripts-and-recordings)) |
| Gamepad | sticks = the two thumbsticks, triggers, bumpers = grips, A/B/X/Y, Start = menu, d-pad walks and turns (the first pad connected, any make; on Windows only while a window of the app's process has focus, the headset window included). Off in automation (`XRMIMIC_HIDDEN`, `XRMIMIC_CONTROL`, `XRMIMIC_SCRIPT`, `XRMIMIC_CLOCK` or an `XRMIMIC_TEST_*` variable set), so that a pad on the desk does not mix into a test: `XRMIMIC_GAMEPAD=1` turns it on there, `0` turns it off anywhere |
| F1 | every shortcut |
| F6 | gives the keys to the interface (Tab, arrows, Enter) and back to the view |
| Close the window | ends the app's session, after asking |

The controllers sit at a fixed offset from the head and aim where you look,
until you move one by itself (Ctrl + drags and wheel, on the controller Tab
picked): from then on it stays where you put it in the room, pointing where
you turned it, while the head walks and looks around, so you can reach for
things, hold a controller still while you look at it from elsewhere, or walk
away from it. The Input tab shows "Put down, R returns it" by its hand; **R** gives
the active controller back to the head.

**Haptics.** What the app sends a controller (`xrApplyHapticFeedback`) shows
as an orange bar down that hand's side of the view while it plays (wider and
redder the stronger it is; a short pulse stays visible about 0.1 s), in the
Input tab under each hand (its strength, how many were sent and the last
one), in the Calls tab, and on the first gamepad's motors (strong motor,
left hand). `XR_MIN_HAPTIC_DURATION` is a 10 ms
pulse, shorter pulses are played and recorded as 10 ms, and
`XR_INFINITE_DURATION` plays until `xrStopHapticFeedback` or the next pulse. The calls check what a runtime must: a vibration action, its set
attached, a subaction path the action has, and a focused session (otherwise
`XR_SESSION_NOT_FOCUSED`, nothing played).

**Play area** (bounded floor): the device has a play area, 2.5 x 2.5 m for
the Quest and Reverb presets and 3.5 x 3 m for the room-scale Index and Vive
(Device tab, "Play area"; `play_area_m=3x2.5`, `0` for none), centred on the
STAGE origin (the floor where the session started, or where
`POST /v1/recenter {"stage": true}` moved it). `xrGetReferenceSpaceBoundsRect`
reports it for STAGE (`XR_SPACE_BOUNDS_UNAVAILABLE` with none, and for other
spaces); changing it while a session runs sends the app
`XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING` for STAGE and the new
bounds after that. When the head comes within 1.2 m of the edge the view shows
the boundary as a blue grid wall, 2.5 m tall, fading in as you get closer.

**Depth** (view switch): shows each eye's depth buffer instead of its
picture, when the app sends one with its projection layer
(`XR_KHR_composition_layer_depth`): greys by distance, 1 / (1 + d/2), so white
at the eye, mid grey at 2 m, darker further away. Ordinary, reversed and
infinite depth ranges are read as the app declares them. Neither Chrome 157
(Windows) nor Chrome 158 (Linux) enables the extension, so only native OpenXR
apps fill it. The greys are the same whatever the eyes' format: what the
window computes itself (the Depth view, the mask's dimming, the boundary, the
passthrough room, the haptics bars, the background) is drawn through a plain
UNORM view of its frame, so sRGB eyes no longer turn a grey of 138 into 194.

**Depth the wrong way up.** Some apps send depth upside down relative to
their colour: Unity's URP does on D3D11 whenever it renders through an
intermediate texture (its XR depth copy, `CopyDepthPass.hlsl`, loads the
source at the destination's pixel and so drops the vertical flip its colour
copy applies; a Unity app rendering straight into the swapchains sends
upright depth). XRMimic checks which way up each app's depth is: a few
times a second the window samples both eyes' colour and depth on a 64 x 64
grid and asks, both ways up, how likely the colour edge at a depth jump (an
object's outline) is to be stronger than where the depth is quiet. The right
way up scores well above 0.5, the wrong way about 0.5, even with busy
textures; three clear votes in a row turn the depth over, and the Depth,
Centre and Reproject views and depth-tested layers line up from the next
frame. Each of the app's frames votes once, so a frame held back does not
vote again. Flat pictures (a wall, an empty sky) give no verdict and change
nothing. Apps whose engine is "Unity" start upside down, others upright;
the log shows the scores and any turn, and `GET /v1/state` whether the depth is
turned over (`session.depth`: `upside_down`, and `checked` while the window may
change it). `XRMIMIC_DEPTH_FLIP=1` or `0` fixes it for an app (no checking),
`detect` starts upright and checks. A test of the depth an app submits wants
`XRMIMIC_DEPTH_FLIP=0`: the views then show it as it came.
`XRMIMIC_DEPTH_CHECK_DUMP=<file>` saves the first check's grids (per eye:
64 x 64 luminance, then 64 x 64 log distance, f32), for study.

**Centre** (view switch): one undistorted picture from a camera halfway
between the eyes instead of the two eye images, for screenshots, recordings
and screen sharing. Nothing is rendered again: the eyes (with their layers, or
the Depth view) are composed off-screen and the centre camera reads them, each
direction from the left eye on the left and the right eye on the right, with
a soft seam between. Without depth that treats everything as far away, so
near things are off by half the IPD (about 1.8 degrees at 1 m, 3.6 at 0.5 m);
when both eyes send depth (native apps, not Chrome) each centre ray is marched
through the eyes' depth buffers to the surface it hits, and near things land
where a centre camera would see them.

**Reproject** (in the bar; not in the Centre view): each eye is drawn again from where it is
now rather than where the app drew it, the way a headset's compositor hides a
late frame (positional timewarp). The same pass as the centre view reads the
frame: with both eyes' depth each ray is marched through it, so near and far
things shift by their own parallax; without depth the frame is only turned
(rotation, everything treated as far away). Where the newer pose sees what
the frame never drew, the gap is black. It shows what the app's frames would
look like on a headset that reprojects; the app sees no difference.

**Depth-tested layers** (`XR_FB_composition_layer_depth_test`, offered by
every preset): a quad, cylinder, equirect or cube layer that chains
`XrCompositionLayerDepthTestFB` is compared per pixel with the projection
layer's depth for that eye (its distance along the view axis against the
depth's), with the layer's compare op (less: the layer shows where it is
nearer), so a panel behind a wall the app drew is hidden by it. Without depth
from that eye the layer is drawn over as usual. `depthMask` is accepted; layers
write no depth of their own.

**Lens mask** (in the bar, on by default): dims, in the Stereo view, what
each eye's lenses would hide, the part of the picture outside the
visibility mask the runtime gives apps (`XR_KHR_visibility_mask`), so you
see what the app need not draw (and what a headset would not show). The
mask comes from the device's field of view: per eye, the ellipse inscribed
in its tangent rectangle with the lower corner on the nose side cut off.
`xrGetVisibilityMaskKHR` returns it for both views of PRIMARY_STEREO as a
hidden triangle mesh, a visible triangle mesh and a line loop, in view-space
tangent coordinates (z = -1), counter-clockwise, all from the same outline;
when the Device tab changes the field of view, sessions that enabled the
extension get `XrEventDataVisibilityMaskChangedKHR` for each view. The
Centre, Reproject and Depth views draw no mask. Tests that photograph the
window start with it off (`XRMIMIC_TEST_MASK=1` turns it on).

**Colour scale and bias** (`XR_KHR_composition_layer_color_scale_bias`):
an `XrCompositionLayerColorScaleBiasKHR` chained on any layer (projection,
quad, cylinder, equirect or cube) changes its colour as the window
composites it: colour * scale + bias, on RGBA as sampled (after an inverted
alpha is turned back), before the layer is blended. It travels with the
frame to `xrmimic-server`.

**Equirect layers, v1** (`XR_KHR_composition_layer_equirect`): the older
`XrCompositionLayerEquirectKHR` gives a radius and a scale and bias in
texture space (the whole sphere maps to (0, 0)..(1, 1), straight ahead at
u = 0.5, straight up at v = 0; the texture is read at uv * scale + bias).
The window draws it as the equirect2 band it amounts to: the part of the
sphere whose texture coordinates fall inside the image, turned to its centre;
where the scale is negative or the image covers less than that band, the
shader reads the texture through the same scale and bias.

**The view configuration's field of view** (`XR_EPIC_view_configuration_fov`):
`xrEnumerateViewConfigurationViews` fills a chained
`XrViewConfigurationViewFovEPIC` with each eye's field of view from the
device (recommended and maximum alike: it cannot change).

**Quad views** (`XR_VARJO_quad_views` v1, ticked by the Varjo XR-4 preset
only, or by hand in the Device tab): an app that enables it also finds
`XR_VIEW_CONFIGURATION_TYPE_PRIMARY_QUAD_VARJO` in
`xrEnumerateViewConfigurations`, and may begin its session with it. That
configuration has four views: 0 and 1 are the stereo context views, as in
PRIMARY_STEREO; 2 and 3 are the focus views, at the left and right eyes'
poses, with a field of view 40% of the context views' tangents, centred in
them, and their own recommended size (0.8 of the context views', so twice
their pixels per degree). `xrLocateViews` returns four views, and
`xrEndFrame` takes a projection layer of four views (or of the two context
views alone). The window draws each eye's focus view over its context view
(view 2 over 0, 3 over 1) at the field of view it was rendered for, its edge
blended softly into the context view over the inset's outer 6%. The Depth,
Centre and Reproject views use the context views only, and the visibility
mask of a focus view is empty. The focus views travel to `xrmimic-server`
with the frame. `--example quad_views_client` is a fake Varjo app (below).

A native 3D scene to look at it with, depth included (a room with a table,
pillars, far boxes, a cube 35 cm and a rod 50 cm from the eyes; WASD and
the mouse move you; it runs until the window is closed):

```powershell
cargo run --release -p xrmimic-runtime --example scene -- centre
```

`-- nodepth` sends no depth, to compare. With `XRMIMIC_TEST_SNAPSHOT` it also
renders the scene from a real camera between the eyes and counts the pixels
where the window's centre view differs: about 0.5% with depth (object
outlines), 2.5% without (the near objects and the table's edges shift).

### The window

A bar floats over the view:

- **The session**, on the left: its state (the dot), the app and its frames per
  second. Click it for the details, the system's OpenXR runtimes (see
  [Switching the system runtime](#switching-the-system-runtime)) and **Open log
  file**.
- **The view**, in the middle: **Stereo**, **Centre** or **Depth**, the
  **Reproject** and **Lens mask** toggles, and the blend mode the app submits.
  What does not apply to the view you picked is greyed out; point at it to read
  why.
- **Actions**, on the right: **Record**, the headset on or off (see User
  presence), the inspector and the shortcuts.

The inspector on the right has four tabs, **Input**, **Device**, **Calls** and
**Library**; its button in the bar hides it and gives the view the whole width.
Clicking in it leaves the keys with the view, so WASD keeps working, except
while you type in a field (Enter or Esc ends that). The pill under the view
shows which hand the keys drive and the main keys.

A recording saved, a device applied or something that failed shows as a notice
in the corner, with what you can do about it. The window asks before closing
ends the app's session, and remembers its size, tab and toggles in
`%LOCALAPPDATA%\XRMimic\window.json` (not in tests, nor with
`XRMIMIC_CONTROL`, `XRMIMIC_SCRIPT` or a stepped clock).

It follows the Windows settings for transparency effects and animations, and
draws at the monitor's scale. The bar and the inspector are the whole
interface: there are no plain Windows controls any more (`XRMIMIC_UI=classic`
is gone). The tests that photograph the window (`XRMIMIC_TEST_SNAPSHOT`) get
the picture alone, filling the window, unless `XRMIMIC_TEST_CHROME=1`.

The window is drawn with [compushady](https://github.com/rdeioris/compushady) on the app's GPU, on the same window loop
on Windows and Linux, and keeps showing the app's frames while it is moved or
resized. `XRMIMIC_HIDDEN=1` never shows it (Windows: it still draws, for the
captures; Linux: the headset runs headless).

`XRMIMIC_WINDOW=off` makes no window at all: no window thread, and no graphics
device for it in the app's process. The user, the control API and
`/v1/capture/eyes` still work; while frames are held back, the eyes are of the
last frame that ended since the pause. On Windows `/v1/capture/window` and
turning a view on fail with the reason; on Linux the headset runs headless, as
with `XRMIMIC_HIDDEN=1`. `xrmimic-server` on Windows ignores the variable: its
window is what reads the app's frames. A window that cannot open, or whose
frames keep failing, counts as no window until it draws again, and
`session.window.error` in `GET /v1/state` says why.

### Passthrough

`xrEnumerateEnvironmentBlendModes` offers OPAQUE (first), ALPHA_BLEND and
ADDITIVE, and each frame's `environmentBlendMode` goes to the window with the
frame. Behind an ALPHA_BLEND or ADDITIVE frame the normal view draws the real
world, and the bar says **Passthrough** (point at it for the camera's name or
"simulated room", and the mode). ALPHA_BLEND puts the projection
layer over it by the layer's alpha, ADDITIVE adds the layer to it. The
layer's alpha is read as its flags say (`BLEND_TEXTURE_SOURCE_ALPHA`,
`UNPREMULTIPLIED_ALPHA`), and `XR_EXT_composition_layer_inverted_alpha` is
supported for every layer. This is what Unreal's stock OpenXR plugin does
after `SetEnvironmentBlendMode(AlphaBlend)`: its scene alpha marks where the
real world shows.

The real world is a webcam's picture when there is one: Media Foundation,
about 1280x720, opened only while frames ask for passthrough and closed a
couple of seconds after they stop (back to OPAQUE, or the session ended). It
is head-locked and fills each eye, as a headset's passthrough does (cropped to
keep its aspect). `XRMIMIC_PASSTHROUGH_FOV_DEG=<degrees>` maps it with the
camera's true horizontal field of view instead, so it covers only part of the
eye with the room around it. It is mirrored only with
`XRMIMIC_PASSTHROUGH_MIRROR=1`. `XRMIMIC_PASSTHROUGH_CAMERA` picks
the camera: unset = the first (none in automation: `XRMIMIC_HIDDEN`,
`XRMIMIC_CONTROL`, `XRMIMIC_SCRIPT`, `XRMIMIC_CLOCK` or an `XRMIMIC_TEST_*`
variable set), a number = that index, text = the first whose
name contains it (ignoring case), `off` = none. `XRMIMIC_PASSTHROUGH_VIDEO=<file>` plays a video
file instead of the camera, in a loop at its own speed: any format Media
Foundation reads (MP4, MOV, WMV, ...), shown head-locked like the camera. Around the picture, and
instead of it when there is no camera or it fails to open (the log says why),
the window draws a simulated room, world-locked in STAGE space: a floor
grid, walls at the play area's edges (4 x 4 m without one), a ceiling, a
table and a door, slightly desaturated like a camera feed. The Depth, Centre
and Reproject views ignore the backdrop. With the headset in
`xrmimic-server`, the server's environment chooses the camera.

### Calls tab

The **Calls** tab lists every OpenXR call the runtime has received, newest
last: the time, the call and its result and duration, errors in red. Click one
for the rest: its number and thread, its arguments as the app passed them
(structs read from the app's pointers, paths and action names spelled out) and,
after a successful call, what the runtime wrote back. It keeps the last 50,000
calls (Chrome makes about 5,000 a second while a session runs), and beyond them
up to as many again of the older calls that are not per-frame, so the frame loop
does not push out what happens once. `/v1/calls` returns those too; the tab
shows them with **Hide per-frame** on.

- **Filter** shows only calls containing the text (name, arguments, outputs or result).
- **Live** follows new calls; picking a call or scrolling up pauses it.
- **Hide per-frame** leaves out what an app calls on every frame (the
  frame loop, view and space locations, action sync and state, swapchain image
  calls, event polls that found nothing, and anything else it has called on three
  frames in a row), so setup, teardown and session events stand out. Polls that delivered an event stay.
- **Errors only** leaves the calls that failed.
- **Clear** empties the record. **Copy**, under a call, copies its full text.

`XRMIMIC_TRACE_FILE=<path>` also writes every call to a file (the only way on
a headless Linux headset); `XRMIMIC_TRACE=0` turns the record off.

### Input tab

Every input of the controllers' interaction profile, on a card for each hand
(the one the keys drive is lit; click the other to switch): the profile the
app's session attached with (before an app attaches, the Device tab's
controllers). Buttons and touches stay down until clicked again, trigger and
grip are sliders (0..1), sticks and trackpads a round pad: drag the dot, it
stays where you let go; a double click centres it. **Let go of everything**
releases a hand. Point at an input for its path, the OpenXR specification's for
that profile (Touch: X/Y and menu on the left, A/B on the
right, thumbrest; Index: trackpad beside the stick, system, and rows of their
own for the pad's and the grip's force, which follow the pad's click and the
grip until you set them;
Vive: trackpad, no stick; WMR; HP; simple controller: select and menu). Each
input shows the app's actions bound to it and what the app reads now.
What the tab holds stays until changed and combines with the keyboard and
gamepad (the larger value or any press wins); a press counts as a touch.
Under each hand's haptics the tab shows its palm pose (`XR_EXT_palm_pose`:
"Palm 0.21, 1.25, -0.35 m / faces right, fingers ahead", in STAGE), and below
the cards where the eyes look and the dpads the app reads with which of their
directions are on ("D-pad: right thumbstick up").

`cargo run --release -p xrmimic-runtime --example scene` has controllers to try it
on: each is drawn at its grip, red as its trigger is pulled, bigger as it is
squeezed, green while A/X is held, with a marker its stick moves. Its test
(`XRMIMIC_TEST_SNAPSHOT=<out.bmp> ... --example scene -- input`) sets inputs
through the tab (`XRMIMIC_TEST_INPUT`) and checks what its actions read.

### Hands

**Hands** at the top of the Input tab (or the **H** key) puts the controllers
down. The session then reports the first hand interaction profile the app
suggested bindings for (`XR_EXT_hand_interaction`'s
`/interaction_profiles/ext/hand_interaction_ext`, then
`XR_MSFT_hand_interaction`'s `/interaction_profiles/microsoft/hand_interaction`;
none if the app suggested neither) and tells the app
(`XR_TYPE_EVENT_DATA_INTERACTION_PROFILE_CHANGED`); unticking brings the
controllers back the same way. `XR_EXT_hand_tracking` hand trackers report 26
joints per hand (OpenXR's joint frames: -Z along the bone, +Y out of the back
of the hand) where the controllers were, palms turned in. The Input tab's rows
become the profile's pinch and grasp (the trigger and squeeze), a curl per
finger, and "out of view" (the hand stops being tracked, and its aim, grip,
pinch and poke poses are lost with the joints). A pinch brings the
thumb tip to the index tip; a grasp closes the hand. `XRMIMIC_HANDS=1` starts with
hands. The Quest presets offer `XR_EXT_hand_tracking` and
`XR_EXT_hand_interaction` (the Device tab ticks them; the Microsoft profile can
be ticked too).

What Chrome does with them (157 on Windows, 158 on Linux): it enables both
extensions, suggests bindings for the EXT hand profile, and its input sources
become hands (`generic-hand-select-grasp`; pinch is `select`, grasp the last
button). `hand-tracking` is a permission of its own ("hand-tracking" in the
site settings, default Ask): Chrome prompts for it, and an unanswered prompt
(automation, an off-screen window) denies the feature, so the page gets
pointers with no `hand`. Granted (answer the prompt, or the smoke's
`--grant handTracking`, DevTools' `Browser.grantPermissions`), every input
source has a `hand` with 25 joints (WebXR drops the palm). By default Chrome
then replaces the joints with a standard-sized hand (its "fallback
anonymization", because XRMimic offers no `XR_FB_hand_tracking_mesh` to scale
with): the pose and pinch follow XRMimic, the bone lengths and radii are
Chrome's. `--webxr-hand-anonymization-strategy=none` passes XRMimic's joints
through unchanged (checked: every distance and radius equal, pinched tips 7 mm
apart). Native apps get the joints too: the scene draws them, and its test
(`XRMIMIC_TEST_SNAPSHOT=<out.bmp> ... --example scene -- hands`) pinches the right
hand and closes the left through the Input tab and checks the profile, the
actions (pinch -> trigger 1.00, grasp -> squeeze 1.00) and the joints (thumb and
index tips 7 mm apart, the fist's middle fingertip 3 cm from the palm).

### Eye gaze

`XR_EXT_eye_gaze_interaction` (spec version 2; the Quest Pro preset offers it,
the Device tab can tick it for the others) is what Unreal's OpenXREyeTracker
plugin and Unity's eye gaze feature use. With it enabled,
`XrSystemEyeGazeInteractionPropertiesEXT` says eye gaze is supported, and a
pose action bound to `/user/eyes_ext/input/gaze_ext/pose` in
`/interaction_profiles/ext/eye_gaze_interaction` gives an action space between
the eyes (the head pose), turned from the head's orientation by the gaze.
`xrGetCurrentInteractionProfile` reports the profile for `/user/eyes_ext`, and
`xrLocateSpace` fills a chained `XrEyeGazeSampleTimeEXT` with the time asked
for. The simulated eyes look straight ahead until the control API turns them
(`POST /v1/eyes {"yaw": 0.3, "pitch": -0.1}`: radians from the head's forward
direction, yaw positive to the left, each within 60 degrees); the Input tab
shows where they look. `{"tracked": false}` loses the gaze, as when the eyes
close: the action reads inactive and its space is not located, until
`{"tracked": true}`.

### Palm pose

`XR_EXT_palm_pose` (spec version 3) adds `/input/palm_ext/pose` to every
controller profile (refused unless the app enabled the extension), and
`/input/grip_surface/pose`, OpenXR 1.1's name for the same pose, is accepted
too. The palm pose is derived from the grip pose: its +X axis is the grip's
(normal to the palm: away from the palm on the left hand, into it on the
right), its -Z axis points along the straightened index finger (the aim ray,
so it is the grip turned 40 degrees back down about X), and it sits 3 cm from
the grip's origin along X, where the palm meets the handle (-X on the left
hand, +X on the right). `GET /v1/state` gives each controller's `palm` beside
`aim` and `grip`.

### User presence

`XR_EXT_user_presence`: `XrSystemUserPresencePropertiesEXT` says presence is
supported, and the app gets `XrEventDataUserPresenceChangedEXT` at every
`xrBeginSession` (the presence then, as the specification asks) and whenever
the user takes the headset off or puts it back on: the headset button in the
bar, the **P** key, or `POST /v1/presence {"present": false}`.
Taken off, a running session goes from FOCUSED to VISIBLE (it still renders,
its actions read inactive, its action spaces are not located and
`xrSyncActions` says `XR_SESSION_NOT_FOCUSED`),
as a headset whose proximity sensor sees no face does; put back on, it is
FOCUSED again. A session begun while the headset is off stops at VISIBLE. The
session state follows presence whether or not the app enabled the extension;
only the event needs it.

### Session states, standby and recentering

A session goes READY, then, once the app has ended its first frame,
SYNCHRONIZED, VISIBLE and FOCUSED (that first frame has `shouldRender` false).
With frames held (`/v1/clock {"paused": true}`, also over a VR restart or a
standby) it stays READY until one is let through: `/v1/clock {"step": 1}`, or a
script's `wait_state`, which does that itself.
On the way out (`POST /v1/close`, `xrRequestExitSession`) it steps down
through VISIBLE and SYNCHRONIZED to STOPPING, then IDLE and EXITING.

`POST /v1/session {"limit": "..."}` (`session("...")` in a script) holds it
back, as the headset's own menu or its sleep does, until `"FOCUSED"` lifts it:

- `"VISIBLE"`: seen but without focus, the headset worn or not;
- `"SYNCHRONIZED"`: the app's frames run with `shouldRender` false;
- `"IDLE"`: standby. The session goes STOPPING, and IDLE when the app calls
  `xrEndSession`; READY comes again when the limit is lifted. Until then the
  app makes no frames, so `frames(n)` has none to wait for: use
  `wait_state("IDLE")`;
- `"LOSS_PENDING"`: the session is about to be lost, and stays so. A session
  the app creates after it starts without a limit.

`"RESTART"` is a standby that ends by itself: the session goes STOPPING, and
READY comes in the same `xrEndSession` call as IDLE. It needs a running session
that has ended its first frame and has not been asked to exit; otherwise the
request fails with 400. A session already IDLE in standby is woken with
`"FOCUSED"`.

The session's state changes before the request returns, and the app finds the
events at its next `xrPollEvent`. A wait sent afterwards therefore does not see
the states passed on the way: wait for the last one, or read `session.states` in
`GET /v1/state`. With `xrmimic-server` the session follows at the app's next
`xrPollEvent`, and `"RESTART"` is refused.

A headset taken off and left to sleep is `presence(false)`, then
`session("IDLE")`; `session("FOCUSED")` and `presence(true)` wake it.

`POST /v1/recenter` (`recenter()`) does what a headset's recenter does: LOCAL
and LOCAL_FLOOR start under the head, facing where it faces, and the app gets
`XrEventDataReferenceSpaceChangePending` for them with the new origin in the
old one. As on a headset the event comes first: a frame the app already waits
for (with frames held, usually the next one) still shows the user from before
the recenter, and the one after it shows the move, so use `frames(2)`. With
`{"stage": true}` STAGE moves there too; the user's poses, which are in STAGE,
then start over from its origin. Recordings keep the user's poses, not
recenters or limits.

An app may start VR again in the same process. The new session finds the user
as the last one left them (head, controllers put down, held inputs, hands,
presence, the limit, the recentered spaces) and paused frames still paused;
between the two sessions the requests that change the user, and
`POST /v1/clock {"paused": ...}`, work on what the next one will find. With
`xrmimic-server` this holds for the sessions of one app process: each app has
its own user, and between sessions the requests reach the user of the session
that started last (409 once that app has gone).

The poses an app locates are those of the frame whose display time it asks
for, however late it asks; velocities are what moved between that frame and
the one before it. `xrWaitFrame` waits until the app has begun the frame
before, and `xrBeginFrame` without a wait is `XR_ERROR_CALL_ORDER_INVALID`.

### Suggested bindings

`xrSuggestInteractionProfileBindings` checks each path against the
specification's list for the profile. One path the profile does not have (an
Index has no `trackpad/click`, a Touch no `squeeze/click`), or whose extension
the app did not enable, refuses the whole suggestion with
`XR_ERROR_PATH_UNSUPPORTED`; the log names the path. A few valid inputs are
accepted but not simulated (the finger curl of a Touch Pro, for one): their
actions are never active, and the log says so. Profiles XRMimic does not
simulate are accepted unchecked.

### Dpad bindings, binding modifications and action set priorities

`XR_KHR_binding_modification` reads an `XrBindingModificationsKHR` chained to
`xrSuggestInteractionProfileBindings` (a count without an array, or a NULL
entry, is `XR_ERROR_VALIDATION_FAILURE`). `XR_EXT_dpad_binding` adds
`/input/thumbstick/dpad_up|down|left|right` and, on trackpads (Index, Vive,
WMR), `/input/trackpad/dpad_up|down|left|right|center` (a thumbstick has no
`dpad_center` in the specification): boolean inputs read from the stick or
pad. An `XrInteractionProfileDpadBindingEXT` in the modifications sets one
input's parameters for one action set; inputs without one use the
specification's defaults (forceThreshold 0.5, released 0.4, centerRegion 0.5,
wedgeAngle pi/2, not sticky). Out-of-range values, a threshold under the
release threshold, or two for the same input and action set are
`XR_ERROR_VALIDATION_FAILURE`; an input that is not a stick or trackpad of the
profile is `XR_ERROR_PATH_UNSUPPORTED`. A stick's deflection works as its
force: a direction turns on at forceThreshold or more and off under
forceThresholdReleased, and never within centerRegion. A trackpad's force is 1
while it is clicked, or on an Index the pad force set for it, and its centre
region is `dpad_center`. Directions are wedges of
wedgeAngle around up, down, left and right (wider than a quarter turn they
overlap, narrower they leave gaps); `isSticky` keeps the first region until
the input lets go; `onHaptic` / `offHaptic` play on that hand when a bound
direction turns on or off. The Input tab shows which directions are on.

Action sets have priorities (`XrActionSetCreateInfo::priority`): when two
active sets bind the same input source (the same identifier, whatever the
component), the higher one takes it and the other's binding is as if it did
not exist (its action reads inactive and zero if nothing else is bound, and
it is not a bound source); equal priorities share it.
`XR_EXT_active_action_set_priority` lets a sync override them: an
`XrActiveActionSetPrioritiesEXT` chained to `xrSyncActions` sets priorities
for that sync only (sets that are not active are ignored; one set twice is
`XR_ERROR_VALIDATION_FAILURE`).

### Device tab

Sets what the runtime reports about the headset: start from a preset (Quest 2,
Quest 3, Quest Pro, Valve Index, Vive Pro 2, Varjo XR-4, Reverb G2; figures
approximate; the Varjo's from its published 3840 x 3744 per eye, 120 x 105
degrees, 90 Hz, with Index controllers and no vendor ID) or
edit the system name, vendor ID, per-eye size, field of view, IPD, eye height,
refresh rate, play area and the controllers' interaction profile, then **Apply**
(or **Revert**). A value that cannot be used is marked in red, and each group
says when it takes effect. The settings are saved in `%LOCALAPPDATA%\XRMimic\device.ini` (from the launcher, in
the `runtime` folder there; `XRMIMIC_DEVICE_FILE` names another file) and also work
on Linux as that file or
`XRMIMIC_DEVICE=<preset>`. Size, refresh rate, name and controllers apply at the
next Enter VR; field of view and the play area at once, IPD with the next
frame.

Some settings are not in the tab. They go in the file, or through
`POST /v1/device` and a script's `device("...")`:

| Key | Sets |
| --- | --- |
| `right_fov_left`, `right_fov_right`, `right_fov_up`, `right_fov_down` | the right eye's own angles, at once, in degrees with OpenXR's signs (left and down are negative). An angle that is not set mirrors the left eye's |
| `left_eye_yaw`, `right_eye_yaw` | that eye's turn about the head's vertical axis, -45 to 45 degrees; positive turns left. Takes effect with the next frame, like the IPD |
| `headset` | `0`: no headset is connected, and `xrGetSystem` returns `XR_ERROR_FORM_FACTOR_UNAVAILABLE`; `1` (default) connects it again. A running session goes on |

The tab leaves them alone when you change something else. `preset=` clears
them, so write them after it; so does changing to another preset in the tab.
The chip of the preset already in use does not, nor does a script's
`device("quest2")` on a Quest 2: use `device("preset=quest2")` there.

**Extensions.** The list at the end of the tab (type to search it) sets which optional OpenXR
extensions the runtime offers (the graphics binding and sandbox ones are always
on): `XR_EXT_local_floor`, `XR_MSFT_unbounded_reference_space` (an
`UNBOUNDED_MSFT` space with its origin where the head started, whatever is
recentered, and no bounds), the Quest 3 / Quest Pro / Reverb G2 controller
extensions, the cylinder, equirect and cube layer extensions (drawn), the
depth layer extension (shown by the Depth view, used by Centre and
Reproject), depth-tested layers, hand tracking and the hand profiles, the
headset's audio devices, eye gaze (`XR_EXT_eye_gaze_interaction`, ticked
for the Quest Pro), the input extensions `XR_EXT_palm_pose`,
`XR_EXT_user_presence`, `XR_KHR_binding_modification`, `XR_EXT_dpad_binding`
and `XR_EXT_active_action_set_priority`, the visibility mask
(`XR_KHR_visibility_mask` v2, shown by Lens mask), the view configuration's field of
view (`XR_EPIC_view_configuration_fov` v2), colour scale and bias
(`XR_KHR_composition_layer_color_scale_bias` v5), v1 equirect layers
(`XR_KHR_composition_layer_equirect` v3) and quad views
(`XR_VARJO_quad_views` v1, ticked for the Varjo XR-4 only). Each preset ticks the
floor and unbounded spaces, the layer shapes, depth, the visibility mask, the
field of view, colour scale and bias, its own controllers' extension and the
five input extensions. Chrome reads the list once per OpenXR instance, which on Windows
lives as long as Chrome, so extension changes apply after restarting Chrome.
Chrome enables what it knows of the list, and WebXR features follow from that
and Chrome's version: unticking `XR_EXT_local_floor` does not take `local-floor`
from a page (Chrome then derives it), while quad layers need no extension at all.
Settings key: `extensions=<comma list>`.

What a WebXR page can tell from these:

| Preset | `inputSources[].profiles[0]`, Chrome 157 Windows | Chrome 158 Linux |
| --- | --- | --- |
| Quest 2 (name "Oculus Quest2") | `oculus-touch-v3` | `oculus-touch-v3` |
| Quest 3 | `oculus-touch` (Chrome 157 does not enable the Touch Plus extension) | `meta-quest-touch-plus` |
| Quest Pro | `oculus-touch` | `meta-quest-touch-pro` (not measured) |
| Valve Index | `valve-index` | |
| Vive Pro 2 | `htc-vive` | |
| Reverb G2 | `hp-mixed-reality` | |

Layers: Chrome 157 on Windows never grants the `layers` feature; Chrome 158 on
Linux does, and projection, quad, cylinder and equirect layers reach XRMimic
(`node tools/smoke/smoke.mjs --eval-file tools/smoke/probe-layers.js` probes it).
Chrome 158 also enables the cube extension and `createCubeLayer` succeeds, but
Chrome never creates a cube swapchain nor sends the layer: cube layers are
only exercised by the native client. The headset window draws quad, cylinder,
equirect and cube layers (see Limits).

Chrome derives `oculus-touch-v3` from the exact system name "Oculus Quest2"
(what Meta's runtime reports); other names give `oculus-touch`. Pages also see
the per-eye size, field of view, IPD and frame rate, never the name itself.

### Switching the system runtime

`xrmimic-select.exe` is the way to switch: it lists the runtimes, makes the one
you pick the system's `ActiveRuntime` (Windows asks for approval), remembers the
one it replaced for **Restore** (one XRMimic after another keeps the runtime
from before the first; with none before, Restore makes none active), and for
XRMimic lets Chrome's sandbox read its folder (see
[Install](#install-windows-package)). It finds the same runtimes as the headset
window, plus the `xrmimic.json` beside it.

Clicking the session in the headset window's bar lists the OpenXR runtimes installed on this
machine (from `HKLM\SOFTWARE\Khronos\OpenXR\1\AvailableRuntimes`, SteamVR, and
this checkout's `xrmimic.json`), with the system's marked Active. Picking
another one and **Switch runtime** makes it the system's `ActiveRuntime` for every OpenXR app; Windows
asks for administrator approval each time. To undo, pick the previous one. When
`xrmimic-select.exe` sits beside the runtime's DLL or the app's exe, or in
`XRMIMIC_HOME`, the window switches through it (`--set`), so Chrome's sandbox is
let in as with the selector; otherwise through an elevated `reg add`. Restore
knows the previous runtime either way.

The window runs inside Chrome's sandbox, so the switch is done by the launcher's
helper (`xrmimic-launch watch`), which runs outside it and exits with Chrome.
It switches only to the runtimes the window lists.

`xrmimic-select.exe --list` prints the runtimes; `--set <manifest>` and
`--restore` switch from a script, and `--unset` removes what `--set` left for
XRMimic: its `AvailableRuntimes` values, the sandbox's access to its folder, and
`ActiveRuntime` when it is XRMimic's, which goes back to the runtime before it,
or to none (exit code 0, or 3 for a manifest or DLL that
is missing, 4 when the registry write failed, 5 when Chrome's sandbox could not
be let in, 6 when Windows did not get approval); `--snapshot <out.png>
[--row <n>]` saves a picture of its window and exits. The elevated half is the
same exe, run as `--set <manifest> --elevated` (or `--unset --elevated`).

On Linux the active runtime is `$XDG_CONFIG_HOME/openxr/1/active_runtime.json`:
the selector makes it a link to the manifest you pick (`xrmimic-linux.json` in a
checkout). A plain file there is first copied beside it
(`kept_runtime_1.json`), and Restore goes back to the copy. The selector never
changes the files for the whole system (`/etc/openxr/1`, `/etc/xdg`): when one of
those keeps XRMimic active, `--unset` names it and exits with 4.

## How Chrome uses it

What Chrome 157 asks of the runtime (logged by XRMimic):

- OpenXR 1.0 with `XR_KHR_D3D11_enable`, `XR_KHR_win32_convert_performance_counter_time`,
  `XR_EXT_local_floor` and, when sandboxed, `XR_EXT_win32_appcontainer_compatible`
  (Chrome drops runtimes without it).
- One 3664×1920 `DXGI_FORMAT_R8G8B8A8_UNORM_SRGB` swapchain, both eyes side by side.
- LOCAL, VIEW and LOCAL_FLOOR reference spaces.
- Bindings for the Microsoft, simple, Touch, Index and Vive controller profiles;
  XRMimic answers as Touch.
- Chrome's XR process runs in an AppContainer: the runtime DLL, manifest and log
  must be in a folder granted to `ALL APPLICATION PACKAGES`. The launcher uses
  `%LOCALAPPDATA%\xrmimic\runtime` for that.
- Chrome asks the user for permission before a page may use VR.
- `bounded-floor` works: Chrome 157 reads STAGE's bounds and the page's
  `boundsGeometry` is the play area's corners (empty when read before the
  first frame: Chrome passes the bounds with the frame data).
- No haptics from WebXR: Chrome 157 gives the controllers' gamepads neither
  `hapticActuators` nor a `vibrationActuator`, so pages cannot send any.
  Native apps can (the scene pulses on each trigger pull).
- Chrome's swapchain is single-sampled (WebXR antialiasing happens in the
  page's own framebuffer), so MSAA swapchains are for native apps.

**WebXR through WebGPU** (`XRGPUBinding`, a WebGPU device drawing straight
into the headset's layer). Chrome 157 has it on Windows, behind two switches
the launcher and the smoke check pass:

- `--enable-blink-features=WebXRGPUBinding` makes `XRGPUBinding` exist in the
  page (an experimental Blink feature);
- `--enable-features=WebXRWebGPUBinding` lets the browser give a session that
  asks for `requiredFeatures: ['webgpu']` its OpenXR swapchain as a shared
  image WebGPU can write (off by default; Chrome keeps only the last
  `--enable-features`, so add others to the same list).

The page asks for an adapter with `xrCompatible: true`, makes
`new XRGPUBinding(session, device)`, a projection layer
(`createProjectionLayer`, `bgra8unorm` preferred), and draws each view into
`getViewSubImage(layer, view).colorTexture` (a 2-layer array, one layer per
eye; `getViewDescriptor()` picks it). Chrome asks for an sRGB swapchain either
way; XRMimic makes Chromium's sRGB images plain RGBA8 underneath, the one
format both of Chrome's halves accept: its shared-image code refuses a typed
sRGB texture (the XR process dies after the first `xrBeginFrame`) and Dawn a
typeless one (the page's device is lost: "Unsupported DXGI format 1b"). The
bytes are the same as before for WebGL sessions, which write sRGB-encoded
values through linear views. `node tools/smoke/smoke.mjs --webgpu` checks the
WebGPU path (red | green eyes, through `XRGPUBinding`).

The runtime logs every entry point it is given and the first calls of each to
`XRMIMIC_LOG` (the launcher prints where). Each run starts the log afresh and
keeps the one before as `xrmimic.log.prev`; processes of one app that are
running together (and a sandboxed process, which cannot tell) share the file.
Layers left out because their values describe nothing to draw (a cylinder
with no radius, an equirect whose upper angle is not above its lower one) are
logged as "layer not drawn" with the values.

## Linux

Chrome 157 and newer can do WebXR through OpenXR on Linux, behind
`--enable-features=OpenXR`, with a Vulkan binding (`XR_KHR_vulkan_enable2`).
XRMimic builds there as `libxrmimic_runtime.so`: it creates Chrome's Vulkan instance
and device, hands out swapchain images on that device, and simulates the user
exactly as on Windows. It also offers `XR_KHR_convert_timespec_time` (XrTime
is `CLOCK_MONOTONIC` in nanoseconds, plus what the frame-stepped clock has run
ahead of it), which LÖVR requires.

With a display (`WAYLAND_DISPLAY` or `DISPLAY` set) the headset window opens
as on Windows, under Wayland or X11: the same bar and inspector, mouse and
keyboard controls, every layer composited, the Stereo, Centre, Depth and
Reproject views, and `/v1/capture/window` reading it back. The app's frames
reach it through images exported from the app's Vulkan device and opened by
the window's on the same GPU. Not there on Linux: the camera and video
passthrough picture (the backdrop is a plain colour). Gamepads need read access
to `/dev/input/event*` (a desktop session's user has it; else the `input`
group), and write access for rumble. Opening a file uses `xdg-open`, deleting a
recording `gio trash`, and the window's settings live in
`$XDG_CONFIG_HOME/XRMimic` (else `~/.config/XRMimic`).

Without a display, or with `XRMIMIC_HIDDEN=1` or `XRMIMIC_WINDOW=off`, the
headset runs headless: the user is driven by the `XRMIMIC_TEST_*` hooks and the control API, and frames
can be checked with `XRMIMIC_CAPTURE` (projection colour only) or the control
API. `/v1/capture/eyes` then reads the projection layer's eyes back (MSAA
ones resolved). `/v1/capture/window` gives the same picture, or, while the
Depth view is on (`POST /v1/views {"depth": true}` or
`XRMIMIC_TEST_DEPTH_VIEW=1`), each eye's depth as the Windows Depth view
draws it (not MSAA depth). Other layers
are not composited headless.

```sh
cargo build --release --locked -p xrmimic-runtime
tools/linux/headless-compositor.sh        # only without a desktop session
export XDG_RUNTIME_DIR=/run/user/$(id -u) WAYLAND_DISPLAY=xrmimic-wl
./xrmimic-chrome.sh http://localhost:8092/
node tools/smoke/smoke.mjs --no-sandbox   # the same smoke check
```

Linux notes:

- Chrome needs a Wayland compositor (or an X server with DRI3) to pass WebXR
  frames to the runtime; under plain `--headless` its GPU process cannot import
  them (`Could not find SharedImageBackingFactory ... OpenXrVulkanBinding`) and
  every frame arrives empty. `tools/linux/headless-compositor.sh` runs GNOME Shell
  headless for that, without root.
- `xrmimic-chrome.sh` leaves Chrome's sandbox on where it can start, and runs
  a Chrome that has none (unpacked without root) with `--no-sandbox`. XRMimic in
  Chrome's Linux XR sandbox is untested: `XRMIMIC_NO_SANDBOX=1` turns it off.
  `XRMIMIC_DEBUG_PORT=9333` opens a DevTools port for scripts; by default there
  is none. While a Chrome runs on the script's profile, a second start is refused.
- XRMimic's frame loop runs at 90 Hz on Linux too, but Chrome 158 under headless
  GNOME Shell delivers about 42 new page frames per second, resubmitting the
  previous one in between. The 120 Hz virtual monitor and both ANGLE backends
  gave the same figure.

## Control API and the frame-stepped clock (for tests)

A test can drive the simulated user and read what the app does while it
runs, over a small HTTP + JSON API in the runtime:

```powershell
$env:XRMIMIC_CONTROL = "127.0.0.1:8790"     # 127.0.0.1:0 picks a free port
$env:XRMIMIC_CONTROL_FILE = "$env:TEMP\xrmimic-control.txt"   # where the port taken is written
$env:XRMIMIC_CLOCK = "step"                  # optional: the frame-stepped clock
```

| Request | Does |
| --- | --- |
| `GET /v1/state` | the device (preset, name, eye size, refresh rates, eye height, field of view per eye, vendor id, `headset` (one is connected), the extensions offered); the newest session's state, its `limit` and the `states` it went through (`last_session`: those of the last one that ended), frame number, app, interaction profile and bindings, `dpad` (each dpad binding's directions), `presence` (the headset is worn), the user (`present`, head, eyes, `gaze` as yaw/pitch and its STAGE pose, each controller's aim, grip and palm poses, inputs, whether it is put down, the keyboard's `active_hand`), haptics (see below), the clock, the `depth` (`upside_down`: read that way, `checked`: the window may turn it over), the `window` (its views, panel, tab, help, where the app's picture is) |
| `POST /v1/head` `{"position": [x, y, z], "yaw": r, "pitch": r}` | move and turn the head (STAGE, metres, radians; any subset) |
| `POST /v1/eyes` `{"yaw": r, "pitch": r, "tracked": true}` | where the eyes look, relative to the head (radians; 0/0 is straight ahead; `XR_EXT_eye_gaze_interaction`), and whether the headset tracks them (any subset) |
| `POST /v1/presence` `{"present": false}` | take the headset off (`true`: put it back on); the session goes VISIBLE while it is off (`XR_EXT_user_presence`) |
| `POST /v1/session` `{"limit": "IDLE"}` | the furthest the session may go, from now on: `VISIBLE`, `SYNCHRONIZED`, `IDLE` (standby), `LOSS_PENDING`; `FOCUSED` lifts it; `RESTART` stops the session and readies it again with `xrEndSession` (see [Session states](#session-states-standby-and-recentering)) |
| `POST /v1/recenter` `{"stage": false}` | LOCAL and LOCAL_FLOOR (with `stage`, STAGE too) start under the head; the app gets the event, then the first frame that shows it |
| `POST /v1/controller/left` or `/right` `{"input": {...}, "replace": false, "put": {...}}` | hold inputs (`trigger`, `squeeze`, `thumbstick: [x, y]`, `button_lower` (A/X), `button_upper` (B/Y), `menu`, touches, `trackpad`, `squeeze_force` and `trackpad_force` (Index; 0..1, `null`: as the grip or the pad's click has it), `curls: [5]`, `hand_hidden`, `disconnected`), added to what is held unless `replace`; `put`: an aim pose `{"position": [...], "orientation": [x, y, z, w]}` to put the controller down at, `null` to give it back to the head |
| `POST /v1/hands` `{"on": true}` | put the controllers down (tracked hands) or pick them up |
| `POST /v1/device` `{"preset": "index"}` or `{"settings": "play_area_m=3x3"}` | change the device as the Device tab does; `next_session` in the answer lists what the running session keeps until the next one (`controllers`, `refresh_hz`) |
| `POST /v1/views` (or `/v1/window`) `{"depth": true, "centre": false, "reproject": false, "mask": true, "panel": true, "tab": "calls", "help": false}` | the window's views, the lens mask, the side panel, its tab (Input, Device, Calls, Library; opens the panel) and the help, any subset; without a window (Linux headless) only `depth` applies, to window captures, and the rest is an error |
| `POST /v1/keys` `{"down": "w", "up": ["w"], "press": "h", "release_all": true, "drag": {"kind": "look", "dx": 40, "dy": 0}, "wheel": 1}` | the window's keyboard and mouse, as if typed on it: hold and let go of keys (W A S D Q E, Shift, Ctrl, arrows, I J K L, F G M 1 2 3, ...), press a toggle (H hands, P presence, R reset, Tab hands over, F9 record), a drag (`look`, `pan`, `hand`, `hand_turn`, in pixels) or wheel notches; answers with the keys held |
| `POST /v1/active_hand` `{"hand": "left"}` | the hand the keyboard's controller keys drive |
| `GET /v1/calls?name=xrEndFrame&since=0&limit=200` (or `POST`) | the app's OpenXR calls as the Calls tab lists them (sequence, time, arguments, result, per-frame or not), newest last: the newest `limit` (200) of those after `since`; `last` is the newest sequence number. `truncated`: more than `limit` match (ask again with the same `since` and a larger `limit`). `dropped`: some that would match are no longer kept (see the [Calls tab](#calls-tab)), so a call missing from the list may still have been made |
| `POST /v1/close` | close the headset window (the session steps down to STOPPING, then IDLE and EXITING) |
| `POST /v1/clock` `{"paused": true}`, `{"step": 10, "wait": true}`, `{"paused": false}` | hold frames back; let a number through (only while they are held, else 409); resume. With `wait` the answer comes once the app has ended the frames let through and the one it was in the middle of, or is a 408 with `ok: false` after 10 s without a frame (what is left of the step is then taken back). A new session needs one frame to get from READY to FOCUSED |
| `GET /v1/wait?frame=N&state=FOCUSED&timeout_ms=5000` | until the app has ended frame N and/or the session is in that state (408 on timeout). A state asked for alone also counts when the session only passed through it since the request; with no session, `EXITING` does when the last one ended so. The wait lets no held frame through, and `FOCUSED` needs one |
| `GET /v1/capture/eyes?format=png` (or `bmp`) | the eyes side by side, as the app drew them: of a frame that starts after the request, or, while frames are held back, of the last one the app ended |
| `GET /v1/capture/window?format=png` | the headset window, drawn after the request. Without a window: on Windows an error with the reason, which `session.window.error` in `/v1/state` gives too; on Linux the eyes, or their depth with the Depth view on |
| `POST /v1/user` `{"head": [x, y, z], "yaw": r, "pitch": r, "eyes": [yaw, pitch], "eyes_tracked": true, "present": true, "hands": false, "right": {"put": {...} or null, "input": {...}}}` | set the user exactly (any subset; what a recording's `set_user` lines do) |
| `POST /v1/script` `{"source": "..."}` or `{"path": "test.rhai"}`, `"async": true` | run a test script; answers with its report when it ends (or at once with `async`) |
| `GET /v1/script` | whether a script runs, and the last report |
| `POST /v1/script/stop` | stop the running script |
| `POST /v1/record` `{"on": true, "path": "rec.rhai"}`, `{"on": false}` | start recording the user; stop and write the recording (answers with its path, frames and text) |

`XRMIMIC_CONTROL_TOKEN=<token>` makes every request carry
`Authorization: Bearer <token>`. Set but empty, it keeps the API off, and the
log says so. The token is optional, but the API runs scripts, and scripts write
files: without one, any program on this machine can use it, and with an address
other than loopback (`127.0.0.1`) so can any machine that reaches it (the log
warns). Web pages cannot: without a token, a request that a browser sends for a
page, or one to a public host name, gets a 403. IP addresses, `localhost`, names
without a dot and names ending in `.localhost`, `.local`, `.lan`, `.internal` or
`.home.arpa` work.

An operation that takes keys answers one it does not know, or a value of the
wrong kind, with a 400 that names it, and changes nothing. A body over 8 MiB gets
a 413.

The control API's held inputs combine with the keyboard, the gamepad and the
Input tab like those do with each other. Inputs also take the short
names `a` / `x` (`button_lower`), `b` / `y` (`button_upper`), `grip` (`squeeze`)
and `stick` (`thumbstick`).

**Losing a controller.** `hand_hidden` puts a hand or controller out of the
cameras' view: its poses are lost, and a controller's buttons still work.
`disconnected` switches the controller off: no poses, inputs or haptics, no
interaction profile for that hand, and an
`XR_TYPE_EVENT_DATA_INTERACTION_PROFILE_CHANGED` when it goes and when it is
back. After a device change the running session keeps its old controllers until
the next session, or until its user goes to tracked hands and back or switches a
controller off and on. What vibrates on a controller ends when it is switched
off, and does not count as a stop; what the app sends it until it is back is
neither played nor counted.

**Haptics in the state**, per hand: `amplitude` now; `count` and `stops`, totals
for the session (a stop with nothing playing counts too); `last`, the newest
vibration as it was sent, with its `time_ns` and `played_ns`, how long it has
played so far or did before it ended or was stopped; `history`, the last 512
vibrations and stops, each with its `time_ns` and `seq` (1 for the hand's
first). When the oldest entry's `seq` is above 1, older ones are gone.

A capture never falls back to an older picture. When its frame has no
projection layer (or could not be copied), `/v1/capture/eyes` answers 504 with
the reason, and the window shows black under the frame's other layers. Without
a window, pictures are read back only while a capture waits or frames are held
back: after a pause that fell between two frames, let one more through (`step`)
before the first capture. With a window, on Linux or with `xrmimic-server`, an
app whose frames come faster than one can be copied (a stepped clock running
free) gets a 504 that says so: pause it first.

**Frame-stepped clock** (`XRMIMIC_CLOCK=step`): `xrWaitFrame` does not wait
for real time; display times advance exactly one period per frame, and the
simulated user moves exactly one period per frame (its walk, turn and the
control API's moves), so a run comes out the same every time and as fast as
the app renders. Display times then run ahead of the wall clock. They stay ahead
when a script hands the clock back, and in the app's next session, so they never
go backwards; the functions that convert between XrTime and the system clock
count that in. Haptics play on this clock too, and the times of action changes
and events are the start of the last frame. With `POST /v1/clock {"paused": true}` frames wait until the test
lets them through, one or many at a time.

The API runs where the headset does: in the app's process, or in
`xrmimic-server` (below). An app in Chrome's sandbox cannot listen on a port,
so for Chrome use the server. The Python suite's `control`, `control_token`,
`stepped_clock`, `eye_gaze`, `palm_pose`, `user_presence`, `dpad` and
`action_set_priority` tests use the API end to end.

## Test scripts and recordings

A test can also run inside the runtime, as a [Rhai](https://rhai.rs) script
that drives the simulated user frame by frame and checks what the app does,
with no HTTP round trips:

```powershell
$env:XRMIMIC_SCRIPT = "C:\tests\trigger.rhai"
$env:XRMIMIC_SCRIPT_REPORT = "C:\tests\trigger.json"   # the report, as JSON
$env:XRMIMIC_SCRIPT_EXIT = "1"                          # quit the app at the end; exit code 1 if it failed
.\xrmimic-run.ps1 "C:\Path\To\Game.exe"
```

```rhai
expect(wait_state("FOCUSED", 20000), "the session is focused");
frames(30);
turn(#{yaw: 0.5}, 20);                       // turn the head left over 20 frames
controller("right", #{trigger: 1.0});        // pull the right trigger
frames(5);
expect(haptics("right").count >= 1, "the app answered with a pulse");
expect(called("xrSyncActions") > 0, "the app reads its actions");
let p = pixel("left", 900, 900);             // [r, g, b, a] of the last frame
expect(p[0] > 200, "red in the middle of the left eye: " + p);
capture("after-trigger.png");               // next to the script
release("right");
frames(1);
```

`XRMIMIC_SCRIPT` runs once the app's first session exists, on a thread of
its own in the app's process (with `xrmimic-server`, set it in the server's
environment). `POST /v1/script` runs one over the control API.

**The clock.** A script holds the frame clock: the session's frames wait
(as with `POST /v1/clock {"paused": true}`) on the frame-stepped clock, and
`frames(n)` lets exactly `n` through and returns once the app has ended them.
With `XRMIMIC_SCRIPT` the frames are held from the session's very first one,
so the same script on the same app sees the same frames every time.
`realtime()` hands the clock back (frames run at the display's rate),
`stepped()` takes it again; at the end of a script it is handed back.

| Function | Does |
| --- | --- |
| `head(#{position: [x, y, z], yaw: r, pitch: r})`, `eyes(#{yaw, pitch, tracked})`, `presence(bool)` | the user, as the control API's `/v1/head`, `/v1/eyes`, `/v1/presence` |
| `session("IDLE")`, `recenter()`, `recenter(#{stage: true})` | hold the session back (standby; `"RESTART"` stops it and readies it again), recenter, as `/v1/session` and `/v1/recenter` |
| `controller("right", #{trigger: 0.7, a: true})`, `release("right")` | hold inputs on a controller (added to what is held; the names of `/v1/controller`, `hand_hidden` and `disconnected` among them), let go of all |
| `put("left", #{position: [x, y, z], orientation: [x, y, z, w]})`, `put("left", ())` | put a controller down at an aim pose, give it back to the head |
| `hands(bool)`, `device("index")` | tracked hands on / off; a device preset (nothing if it is already that one). What the session keeps until the next one is a line in the report's log |
| `device("ipd_mm=70")`, `device(#{ipd_mm: 70, eye_width: 1600})` | device settings, as the Device tab writes them (an error names a bad key or value) |
| `key("w", true)`, `press("h")`, `release_keys()` | hold or let go of a window key, press a toggle key, let go of all (as `/v1/keys`) |
| `drag("look", dx, dy)`, `wheel(n)`, `active_hand("left")` | a mouse drag (`look`, `pan`, `hand`, `hand_turn`), wheel notches; the hand the keys drive |
| `views(#{depth, centre, reproject, mask})`, `window(#{panel, tab, help})`, `close()` | the window, as `/v1/views`; close it (the app is asked to quit) |
| `record("rec.rhai")`, `record()`, `record_stop()` | record the user (next to the script, or the recordings folder); stop and write it (its `path`, `frames`, `script`) |
| `set_user(#{...})` | set the user exactly, as `POST /v1/user` (what recordings write) |
| `turn(#{yaw: r, pitch: r}, frames)`, `walk([dx, dy, dz], frames)` | turn the head by, or move it by (STAGE metres), evenly over that many frames |
| `frames(n)`, `frame()` | let `n` frames through and wait until the app ended them; the frames ended so far |
| `wait_state("FOCUSED", timeout_ms)` | until the session is in that state (true) or the time is up (false); frames go through one at a time meanwhile. To wait for the app's next session, give it clearly more than 5 s: with less left, `xrDestroySession` waits for the script, and the next session cannot start |
| `realtime()`, `stepped()`, `sleep(ms)` | hand the clock back, take it again; wait in wall-clock time |
| `state()` | everything `GET /v1/state` returns, as a map (`state().session.user.yaw`) |
| `pixel(eye, x, y)` | `[r, g, b, a]` of the app's last frame (`eye`: 0 / 1 or `"left"` / `"right"`, pixels of that eye) |
| `eye_size()` | `[width, height]` of one eye as the app drew it |
| `capture("eyes.png")` | the eyes side by side as PNG (`.bmp`: BMP); relative paths are next to the script |
| `window_pixel(x, y)`, `window_size()`, `capture_window("w.png")` | the headset window's picture (where the app's picture is in it: `state().session.window.picture`); without a window, on Linux the eyes side by side (grey depth with the Depth view), on Windows an error with the reason (also in `state().session.window.error`) |
| `haptics("right")` | that hand's haptics as in `GET /v1/state`: `amplitude` now, `last` vibration (`duration_ns` as sent, `played_ns`), `count`, `stops`, `history` (the last 512, with `seq` and `time_ns`: on the stepped clock the start of the frame, else the system clock, which display times may be ahead of) |
| `states()`, `profile()`, `dpad("right")` | the session states so far; the current interaction profile; that hand's dpad bindings (`dpad("right").thumbstick.up`) |
| `calls("xrEndFrame")`, `calls("xrEndFrame", n)` | the app's calls to that function (the last 200, or `n`), with `args`, `result`, `per_frame` (in the app's process only, as `called`) |
| `called("xrLocateHandJointsEXT")` | how many times the app called that function (counted where the script runs: with `xrmimic-server`, the app's calls are in its own process and this reads 0) |
| `fps()` | frames per wall-clock second since the last `fps()` (or the start) |
| `expect(cond, "msg")` | a check: recorded, and the script goes on |
| `require(cond, "msg")` | a check that ends the script when it fails |
| `near(a, b, tol)` | numbers, or arrays of them, within `tol` |
| `log(msg)`, `print(msg)` | a line in the report and the log |
| `on("state", \|s\| ...)`, `on("haptic", \|h\| ...)`, `on("frame", \|f\| ...)` | called as the script sees the session's state change, a vibration, each frame (`f.frame`) |

Numbers in scripts are 32-bit floats, like the runtime's own. A script can
`import "lib/helpers" as h;` other scripts by a path relative to its own.

Headless, every function works except where there is no window to show:
on Windows the window exists while hidden (`XRMIMIC_HIDDEN=1`), so its
views, panel and captures all work (with `XRMIMIC_WINDOW=off` there is none,
and they fail with the reason); on Linux without a display there is no
window, so `views(#{depth})` is the only view (window captures are then the
eyes, or their depth), and `centre`, `reproject`, `mask`, `panel`, `tab` and
`help` fail with a message saying so; a headless `xrmimic-server` on Linux
gets only the eyes, so not even the Depth view. While a script holds the
clock, captures and pixels are of the last frame the app ended; when that frame
has no projection layer, `capture()`, `pixel()` and `eye_size()` fail with a
message saying so (`try` / `catch` it while an app loads).

### The script suite

`tests/scripts/*.rhai` checks that everything a user can do can be scripted,
one feature per script, on a small test app:
`examples/probe_client` (Vulkan, Windows and Linux) draws what it reads as a
4 x 4 grid of coloured cells per eye (each controller input, the session
state, the device, hand tracking, the profile, eye gaze, the palm, presence,
its menu action set and the pulses it sent) and a marker where each grip
projects, so a script checks the app's side with `pixel()`; the table is at
the top of `probe_client.rs`. A few scripts run on the D3D11 demo (`scene`,
Windows) for its depth and views.

```powershell
cargo build --release --lib --bins --examples
python tests\scripts.py               # every script, 4 at a time; one line each, exit code 1 on a failure
python tests\scripts.py -k haptics    # the ones with "haptics" in the name
python tests\scripts.py --server      # with the headset (and the scripts) in xrmimic-server
```

Each script runs headless (`XRMIMIC_HIDDEN=1`, `XRMIMIC_SCRIPT`,
`XRMIMIC_SCRIPT_REPORT`, `XRMIMIC_SCRIPT_EXIT=1`, `XR_RUNTIME_JSON` at this
build, a device file and recordings folder of its own) in a fresh process of
its app; the runner prints PASS / FAIL / SKIP with the checks, frames and
milliseconds, and trusts the report and the exit code of the app (with
`--server`, the server's too). On Linux the `scene` scripts are
skipped; with `--server`, `calls` is (the app's calls are counted in its own
process). To add one, write
`tests/scripts/<feature>.rhai`: comment lines at the top say what it checks
and which app it needs, then `import "lib/probe" as probe; probe::start();`
and the steps (`probe::cell("right", "trigger")` reads a cell,
`probe::reads(eye, cell, [r, g, b])` compares one, `probe::find(eye, rgb)`
finds a marker). Header lines the runner reads: `// app: probe | scene`,
`// platform: windows | linux`, `// env: NAME=value`, `// device: key=value`,
`// server: skip`, `// expect: fail <text>`, `// absent: <text>`,
`// log: <text>`, `// repeat: 2` with `// identical: <file>`, `// file: <file>`,
`// timeout: <s>`.

**Chrome scripts** (`tests/scripts/chrome_*.rhai`, `// app: chrome`) run the
same way on a real WebXR page in Chrome (Windows: Chrome 158 here; Linux:
Chrome 159 here; `CHROME=<path>` names another, else the runner looks for the
default install on Windows and, on Linux, `~/chrome/opt/google/chrome/google-chrome`
(an unpacked package), then `google-chrome` and `google-chrome-stable` on the
`PATH`; without one they are skipped, "Chrome not found"). Chrome's
XR process is sandboxed, so for each script the runner starts
`xrmimic-server` with the script (on a pipe of its own) and Chrome against it:
a profile of its own in the script's work folder (granted to the
AppContainer), `XR_RUNTIME_JSON` at a copy of this build's runtime there
(never the system's runtime), `--headless=new` (`XRMIMIC_CHROME_WINDOW=1`: an
off-screen window instead), and `XRMIMIC_SERVER=local`. The page,
`tests/chrome/probe.html`, is served on localhost; the runner grants WebXR's
permissions over the DevTools protocol (`vr`, and `handTracking` when the
script asks for `hand-tracking`) and calls `webprobeStart(features)` with
`Runtime.evaluate` and `userGesture: true`, a gesture inside the page with no
OS input. The page draws what it reads into each eye as a 4 x 5 grid of
coloured cells (the Gamepad's buttons and axes, select and squeeze events,
visibility, views, field of view and IPD, XRHand joints and pinch, the
profile, the viewer, grip and target ray poses, its frame time, layers and
haptics; the table is at the top of the page), so scripts check the page's
side with `pixel()` through `lib/webprobe.rhai` (`web::start()`,
`web::rgb(eye, "trigger")`, `web::reads(eye, cell, [r, g, b])`). When the
script's report is written the runner keeps the page's figures
(`window.webprobe`) as `page.json`, checks the `// page-expect: <JS>` lines
against them, and ends Chrome and the server by their PIDs (Chrome's GPU and XR
processes take up to some 15 s to go; the runner waits for them at the end).
More header lines for them: `// features: hand-tracking,layers` (the
optional features asked for), `// restart: 1` (the page enters VR again,
with a fresh gesture, each time its session ends, that many times),
`// page: <name>` (another page in `tests/chrome`), `// chrome-args: ...`.
One Chrome runs at a time.

What Chrome 158 on Windows gives a page, as the scripts check it: Quest 2's
Touch controllers as `oculus-touch-v3` (`xr-standard`, 7 buttons: trigger,
squeeze, an empty touchpad slot, thumbstick, A / X, B / Y, the thumbrest's
touch; 4 axes, the stick's y pointing down); select and squeeze events from
the trigger and grip; viewer, grip and target-ray poses; `visible-blurred`
with no input sources while the headset is off; `hand-tracking` (granted by
DevTools) with 25 joints and `generic-hand-select-grasp`; a device preset's
controllers at the next session (the field of view at once, IPD with the next
frame); a new session after the headset closes; frame times that follow the stepped
clock, so a script's eyes come out byte for byte the same on every run. What
it does not: haptics (no `hapticActuators`, no `vibrationActuator`: XRMimic
gets no vibration), the `layers` feature (not granted, even with the Blink and
browser `WebXRLayers` switches; the layers script checks the projection
picture then, and the quad layer in the window where granted), and
the left menu button, which is Chrome's own: pressing it ends the session
from the browser's side.

On Linux headless Chrome cannot hand WebXR frames to the runtime (every frame
arrives empty), so the runner starts a headless GNOME Shell of its own
(`dbus-run-session gnome-shell --headless`, no root; ended by its process
group when the run ends) unless `WAYLAND_DISPLAY` names a desktop's, and puts
Chrome (`--ozone-platform=wayland`) and the headset window on it: the window
is not hidden there, as Linux's hidden headset has no window at all and
composites only the projection. On its own compositor Chrome gets no D-Bus
session (`DBUS_SESSION_BUS_ADDRESS=disabled:`); on the desktop's bus with no
desktop running it waits 25 s for a reply before it starts. Chrome's sandbox
is kept where it can start (its `chrome-sandbox` helper root-owned and setuid,
or user namespaces open to the user); else Chrome refuses to run unsandboxed
and the runner passes `--no-sandbox`. That is the case for an unpacked Chrome
on Ubuntu 23.10 and newer (AppArmor keeps user namespaces from programs
without a profile), so whether a sandboxed Linux Chrome reaches the server's
Unix socket is untested here.

| | Chrome 158, Windows | Chrome 159, Linux |
| --- | --- | --- |
| graphics | D3D11 | Vulkan (ANGLE): the page's frames come upside down, said by each view's field of view (`angleUp < angleDown`); XRMimic turns them over for the window and the captures |
| `layers` | not granted | granted: a quad and a cylinder layer, composited by the window |
| OpenXR instance | one for Chrome's life | one per session, with the extensions Chrome read first (XRMimic keeps offering what it offered once, so a preset without hand tracking chosen between sessions does not stop the next) |
| controllers, buttons, select and squeeze, hands, presence, poses, stepped clock, menu, haptics | as above | the same |

**The report** is logged, shown in the window's Library tab when the script was
started there, returned by
`/v1/script` and, with `XRMIMIC_SCRIPT_REPORT`, written as JSON: `passed`,
`checks`, `failed`, `failures` (each with the frame it happened on and its
message), `results` (every check), `error` (a script error, with its line),
`log`, `frames` and `duration_ms`. `XRMIMIC_SCRIPT_EXIT=1` asks the app to
quit when the script ends (as closing the window does); a failed script ends
the process with exit code 1 once the session is gone, and a process still
running 15 s later is ended with 4 (the script passed, but the app did not quit)
or 1. The report is written before that, so check the exit code as well: only it
shows an app that hung or crashed on the way out. With `xrmimic-server` the code
is the server's, which ends with 0 or 1 once the app's session is gone.

**Recording.** The window's **Record** button (or F9), or
`POST /v1/record {"on": true}`, records the user while you play: each frame
the app ends adds what changed since the frame before (head, eyes, presence,
hands, each controller's put-down pose and inputs). Stopping writes it as a
script and offers to replay it: the device preset, then `set_user(#{...})` lines between `frames(n)`
lines.

```rhai
// XRMimic recording: 412 frames of "MyGame", from its frame 830.
device("quest2");
set_user(#{head: [0.0, 1.6, 0.0], yaw: 0.0, pitch: 0.0, eyes: [0.0, 0.0], present: true, hands: false, left: #{...}, right: #{...}});
frames(1);
set_user(#{yaw: 0.0125, right: #{input: #{trigger: 1.0, trigger_touch: true}}});
frames(3);
...
```

The window's recordings go to `XRMIMIC_RECORD_DIR` (default
`Documents\XRMimic`, `recording-1.rhai` and on). The inspector's **Library** tab
lists them, with any other script in that folder: replay one on the running
app, stop it, rename it or move it to the Recycle Bin. A recording is just a
script: replay it there, or with `XRMIMIC_SCRIPT` or `/v1/script`, add checks and
captures to it, or cut it up. Replays run on the stepped clock from the
session's first frame, so an app that animates by its predicted display
times draws the same frames on every replay (the demo's spinning cube does).

## The headset in its own process (xrmimic-server)

By default the simulated headset (the user, the window and its tabs, the
control API) lives inside the app's process. `xrmimic-server` runs it in a
process of its own instead, and apps reach it over a named pipe (Windows)
or a Unix socket (Linux):

```powershell
cargo build --release -p xrmimic-server
$env:XRMIMIC_CONTROL = "127.0.0.1:8790"   # optional: the control API, now the server's
target\release\xrmimic-server.exe          # keep it running

# in the app's shell (Chrome: the shell that starts it)
$env:XRMIMIC_SERVER = "local"
```

- One server serves several apps one after another; the headset window opens
  with each app's session. The Device tab, the keyboard and gamepad,
  the control API and the frame-stepped clock work as they do in-process.
- Settings of the headset are read where it runs: `XRMIMIC_GAMEPAD`, and the
  variables that turn the gamepad off in automation, must be set for the server.
  Set for the app alone they do nothing.
- The app's runtime still makes its swapchains and copies each frame into
  shared textures. The server takes those handles out of the app's process,
  so frames are never copied twice.
- The pipe admits only processes of the user who runs the server, Chrome's
  sandboxed XR process among them.
- `XRMIMIC_SERVER_PIPE=<name>` picks another pipe (default `xrmimic`), so
  several servers can run at once. Set the same name for the server and the
  app. A second server on the same name refuses to start. On Windows so does a
  new one while an app still holds its connection to a server that ended: close
  the app first.
- With `XRMIMIC_SERVER` set and no server reachable, `xrCreateSession`
  fails rather than quietly falling back to an in-process headset.
- The app's `XRMIMIC_TEST_*` variables travel with the session to the
  server's window, except `XRMIMIC_TEST_SNAPSHOT` (it names a file to write)
  and `XRMIMIC_TEST_SWITCH_TO` (it changes the system's runtime): set those two
  for the server.

On Linux the same steps apply (`target/release/xrmimic-server`, then
`XRMIMIC_SERVER=local` for the app):

- The socket is `$XDG_RUNTIME_DIR/xrmimic-<name>.sock` (`<name>`:
  `XRMIMIC_SERVER_PIPE`, default `xrmimic`), or
  `/tmp/xrmimic-<uid>-<name>.sock` when `XDG_RUNTIME_DIR` is unset. Only the
  same user may connect (mode 0600). A socket file left by a server that is
  gone is replaced; a second server on a live one refuses to start.
- The app's runtime runs the frame hub whether or not it has a display,
  and sends the file descriptors of its shared images and timeline
  semaphore with the frame that first names them (when the hub remakes a
  ring), so frames are never copied twice here either. The server opens
  them on the app's GPU.
- With a display the server opens the usual headset window. Without one it
  runs headless, and the control API's `/v1/capture/eyes` and
  `/v1/capture/window` both answer with the eyes, read from the shared
  images (no layers, no Depth view).
- Camera passthrough stays Windows-only, as in-process. Whether
  Chrome's sandboxed XR process may reach the socket has not been tried.

## Vulkan apps on Windows

Besides `XR_KHR_D3D11_enable`, the Windows runtime offers both
`XR_KHR_vulkan_enable` and `XR_KHR_vulkan_enable2`, so Vulkan engines such as
Godot 4, LÖVR (v2) and Unreal Engine (v1) can run against it.

- v2: the app's Vulkan instance and device are created through
  `xrCreateVulkanInstanceKHR` and `xrCreateVulkanDeviceKHR`. XRMimic adds
  `VK_KHR_external_memory_win32`, `VK_KHR_external_semaphore_win32` and
  timeline semaphores to the device, where the GPU has them (the log's
  `vkCreateDevice for the app` line lists the extensions added).
- v1: the app creates its instance and device itself, with the extensions
  `xrGetVulkanInstanceExtensionsKHR` and `xrGetVulkanDeviceExtensionsKHR`
  list (external memory and semaphores, dedicated allocation). Its device
  has no timeline semaphores, so the copies below are synchronised on the
  CPU instead of through the shared fence.
- Either one with a device that lacks those extensions: Unity (v2), when VR
  starts after its renderer, answers `vkCreateDevice` with the device it already has. The
  D3D11 textures cannot be imported there, so each frame is read back into
  memory and uploaded, with CPU waits. The log's `Vulkan session` line says
  which way is used.
- XRMimic uses the app's queue only in `xrEndFrame` and at a swapchain's first
  `xrAcquireSwapchainImage` (on Linux too). It waits for its own copies when a
  swapchain or session is destroyed, not for the app's work: the app must
  finish that before `xrDestroySwapchain` or `xrDestroySession`.
- A swapchain the GPU cannot make is refused, on Linux too, and the log says
  why: `XR_ERROR_FEATURE_UNSUPPORTED` for its sample count, usage, mips (also
  more than its size has) or layers, `XR_ERROR_VALIDATION_FAILURE` for a width
  or height over the GPU's limit.
- Either way the physical device (`xrGetVulkanGraphicsDevice2KHR` or
  `xrGetVulkanGraphicsDeviceKHR`) is the GPU that D3D11 apps are told to use.
- The app renders into ordinary Vulkan swapchain images. At `xrEndFrame`,
  XRMimic copies the layers it uses (eyes, quads, depth) into D3D11 textures
  imported into the app's device. The copies run on the app's queue: MSAA
  colour is resolved, and depth goes through a buffer into a float texture.
  A shared fence tells the D3D11 side when they are done. From there a frame
  goes the way a D3D11 app's does, so the window, its views and
  `xrmimic-server` all work.
- Formats: `B8G8R8A8` and `R8G8B8A8` (UNORM and sRGB), `R16G16B16A16_SFLOAT`,
  and for depth `D32_SFLOAT`, `D16_UNORM` and `D32_SFLOAT_S8_UINT`.
  `D24_UNORM_S8_UINT` and MSAA depth swapchains are not offered yet.
- `XR_KHR_vulkan_swapchain_format_list` (v4, offered wherever Vulkan is, on
  Windows and Linux): an `XrVulkanSwapchainFormatListCreateInfoKHR` chained on
  `xrCreateSwapchain` makes the images `MUTABLE_FORMAT`, with a
  `VkImageFormatListCreateInfo` listing those formats (on Vulkan 1.2 GPUs), so
  the app can view a UNORM swapchain as sRGB. Formats of another size class
  are refused (`XR_ERROR_VALIDATION_FAILURE`).
- `cargo run --release -p xrmimic-runtime --example vk_client` is a small
  Vulkan client. With `XRMIMIC_TEST_SNAPSHOT=<out.bmp>` it checks the window's
  picture: `-- msaa`, `-- array` (both eyes in one two-layer swapchain),
  `-- depth`, `-- depth16` and `-- depth32s8` (finite reversed Z, as Godot
  sends it) cover MSAA eyes, array swapchains and the Depth view.
  `-- v1` (alone or with any of those) makes the client create its own
  instance and device through `XR_KHR_vulkan_enable`. `-- late` (likewise)
  hands back a device made earlier without extensions, as Unity does. `-- formatlist`
  makes R8G8B8A8_UNORM eye swapchains that list UNORM and SRGB, clears them
  through SRGB views in a render pass, and checks the window shows the
  sRGB-encoded values (188 for 0.5, where a UNORM view would give 128).

## D3D12 apps on Windows

The Windows runtime also offers `XR_KHR_D3D12_enable`. It takes frames the
same way as for Vulkan apps. Swapchain images are D3D12 committed resources
on the app's device, in `RENDER_TARGET` (colour) or `DEPTH_WRITE` (depth)
state. Each image has a shared D3D11 texture as its proxy, opened in the
app's device. At `xrEndFrame`, XRMimic copies the used layers into the
proxies on the app's queue: MSAA colour is resolved, and depth goes through
a buffer. A shared fence then hands the proxies to the D3D11 path.
`xrGetD3D12GraphicsRequirementsKHR` names the same adapter as the D3D11
requirements, at feature level 11_0. Formats: the D3D11 colour formats, and
for depth `D32_FLOAT`, `D16_UNORM` and `D32_FLOAT_S8X24_UINT`.
`D24_UNORM_S8_UINT` (its depth plane would need unpacking) and MSAA depth
swapchains are not offered. `--example d3d12_client` is the D3D12 twin of
`vk_client`, with the same checks and the modes `msaa`, `depth`, `depth16`,
`depth32s8` and `depth-srgb`: `depth` with sRGB eyes, whose depth greys must come out as plain values (within 6 of
1 / (1 + d/2), as in every depth mode). `XRMIMIC_D3D12_DEBUG=1` turns
on the D3D12 debug layer and prints its messages.

## OpenGL apps on Windows

The Windows runtime also offers `XR_KHR_opengl_enable`, for apps that bind
a WGL context (`XrGraphicsBindingOpenGLWin32KHR`). It needs GL 4.5
(`xrGetOpenGLGraphicsRequirementsKHR`) and `WGL_NV_DX_interop2`, so in
practice an NVIDIA or AMD driver. Swapchain images are GL textures made in
the app's context (`GL_TEXTURE_2D`, `GL_TEXTURE_2D_ARRAY`, or their
multisample kinds). Each image has a D3D11 proxy on XRMimic's own device,
opened in GL through the interop. At `xrEndFrame`, on the app's thread and
in its context, XRMimic locks the proxies, copies the used layers in and
unlocks them; the lock is the sync. The copy turns the picture the right
way up, since GL's rows start at the bottom: colour goes by a blit (MSAA is
resolved first), and depth is drawn into a float proxy (sample 0 for MSAA).
Sub-image rectangles count from the bottom, as in GL. The GL state the
copy touches is put back. Formats: `GL_SRGB8_ALPHA8`, `GL_RGBA8` and
`GL_RGBA16F`, and for depth `GL_DEPTH_COMPONENT32F`, `GL_DEPTH24_STENCIL8`,
`GL_DEPTH_COMPONENT16` and `GL_DEPTH32F_STENCIL8`. Cube map swapchains are
not offered, only mip 0 is shown, and the session's context must be the
current one at `xrEndFrame` (frames from another, shared, context are not
shown). `--example gl_client` is the GL twin of `d3d12_client`, with the
modes `msaa`, `array`, `depth`, `depth16` and `depth24`; its debug context
fails the run on GL errors.

## Tests

```powershell
python tests\all.py                   # a release build and everything below, one after another
cargo test --workspace --locked
python tests\runner_test.py           # the launchers and the test runner, with stand-ins for the app
python tests\xrmimic_test.py
python tests\scripts.py
python tests\clients.py               # the native clients below, each in every mode
node tools\smoke\smoke.mjs
```

`.github/workflows/ci.yml` runs what needs no GPU, `tests/xrmimic_test.py` on
a hosted `windows-2022` runner included. A test whose DLL or program is
not built fails; two GPU tests in `cargo test` pass without a Vulkan GPU having
checked nothing, and fail there with `XRMIMIC_REQUIRE_GPU=1`.

`tests/xrmimic_test.py` checks every feature from Python with nothing but the
standard library: `ctypes` loads `xrmimic_runtime.dll` the way the OpenXR
loader does, makes a D3D11 device through `d3d11.dll`, and renders with plain
clears and texture uploads; `unittest` runs 40 tests (about a minute and a
half; twice that on a hosted runner), each
in its own process because XRMimic reads some settings once per process. They
cover the API (extensions, properties, strings and paths, the session's states,
reference spaces and STAGE bounds, swapchain formats and the errors a runtime
must give, what `xrEndFrame` refuses, captures of the newest frame only, frame
pacing, time conversion, actions, suggested bindings, bound sources, haptics, the visibility mask's
three meshes per eye and its change event, the EPIC field of view), the
simulated head motion, a controller put down by itself, the Input tab, hands, a
device preset and a play-area change, a headset without a window
(`XRMIMIC_WINDOW=off`: captures, two unlike eyes, a restart, no headset), and in
the window's snapshots:
projection, quad (both eyes, one eye), cylinder, equirect and cube layers, both
eyes in one array swapchain, MSAA colour and depth, the Depth and Centre
views, reprojection with and without depth, depth-tested layers, the
boundary and the haptics bar.
Test scripts are covered over `/v1/script` (`script_api`: checks, errors,
hooks, pixels, `/v1/user`, a recording replayed) and on the native demo
(`DemoScriptTest`, which needs `cargo build --release --examples`): a passing
script, a failing one (report and exit code 1), and a recording of the demo
replayed twice with identical eye captures. Run `python tests\scripts.py`
alongside (the script suite, above).
`XRMIMIC_PY_SERVER=1` runs every test with its headset in an
`xrmimic-server` started for that test. `-v -k <name>` runs one; `--scenario <name>` runs one scenario in this process
and prints its checks; `XRMIMIC_TEST_DLL` points it at another build (a build
with six features broken on purpose fails exactly the tests for them).

The unit tests cover the pose and projection math, frame pacing, binding paths
and the runtime list. The smoke check starts its own off-screen Chrome against
the runtime, grants the VR permission through DevTools (no prompt, no input on
your desktop), and checks that:

- a session starts and the submitted eyes are captured red | green as drawn;
- a scripted head turn and walk reach the page's viewer pose;
- both Touch controllers appear with scripted trigger, A, grip and stick values;
- closing the headset ends the session, and a new session starts after it;
- a runtime-switch request from the sandboxed window reaches the helper
  (dry run: the registry is not touched).

`--system-runtime` leaves `XR_RUNTIME_JSON` unset and copies nothing, so Chrome
loads the system's active runtime: make it XRMimic with `xrmimic-select.exe`
first. Built files (the helper, the server, and the DLL it otherwise copies)
come from `CARGO_TARGET_DIR` when that is set. With the minimal app:

```powershell
cd tools\webxr-minimal; python -m http.server 8093   # in another shell
node tools\smoke\smoke.mjs --system-runtime --url http://localhost:8093/ --click "#enter" --read "document.getElementById('status').textContent"
```

`cargo test -p xrmimic-select` runs `--set`, `--list`, `--restore` and `--unset`
against a test key: `XRMIMIC_SELECT_REG_ROOT` points every read and write at
`HKCU\Software\XRMimicTest\OpenXR\1` (or the `HKCU\...` key it names) instead
of HKLM, which needs no elevation, and keeps the previous runtime there too. On
Linux it names a folder to use instead of `$XDG_CONFIG_HOME`.

`--webgpu` draws the first session through WebGPU (`XRGPUBinding`) instead of
WebGL. `--url <page> --click <selector>` drives someone else's page through
its own Enter VR control instead (standing still: the scripted walk and the
headset close are only for the smoke's page); `--read <expression>` prints
what the page shows afterwards, `--run-ms` sets how long the session runs and
`--capture-frame <n>` which frame `XRMIMIC_CAPTURE` keeps (`capture.bmp` in
the work folder):

```powershell
node tools\smoke\smoke.mjs --url "https://rdeioris.github.io/renderia-furnish/?seed=5&furnish" --click "#vr" --run-ms 12000 --capture-frame 600 --read "document.getElementById('vr').title"
```

Quad layers are checked without a browser (Chrome 157 on Windows cannot send
them) by a native OpenXR client that drives the runtime directly:

```powershell
$env:XRMIMIC_TEST_SNAPSHOT = "$env:TEMP\quad.bmp"; cargo run --release -p xrmimic-runtime --example quad_client
```

It submits a blue projection layer, a mostly transparent cube layer turned
90 degrees (two patches of its +X face below the horizon), an equirect band at infinity above the
horizon (orange / white over purple / black), a cylinder layer around the start point
(radius 2 m, 1 rad wide, magenta left part, cyan right part), an opaque quad
1.5 m ahead (yellow top, red bottom) and a green left-eye-only quad, lets the
headset window photograph itself, then projects the layers with the eye poses
it was given and checks the colours where they must be: position, size,
curvature, orientation, layer order and eye visibility. Without
`XRMIMIC_TEST_SNAPSHOT` it just shows them for 60 s, on top of other windows.
Each eye also sends a depth buffer (left: 1 m, ordinary Z; right: 4 m,
reversed infinite Z); with the argument `depth` (`... --example quad_client
-- depth`) the window starts in its depth view and the client checks the
greys instead. `-- centre` and `-- centre-nodepth` paint two stripes on a
wall 0.5 m ahead where each eye sees them and check that the centre view puts
them where a centre camera sees them (with depth) or where the nearer eye
does (without). `-- reproject` / `-- reproject-nodepth` send frames that claim
eye poses 6 cm left of the real ones, with the stripes where those stale eyes
see them, and check that the reprojected eyes move them to where the eyes see
them now (with depth) or leave them (rotation only). `-- depthtest` depth-tests
the yellow and red quad 1.5 m ahead: hidden behind the left eye's 1 m, shown in
front of the right eye's 4 m. `-- passthrough` ends its frames with
ALPHA_BLEND and a projection layer that is opaque red in each eye's left half
and alpha 0 in its right half, and checks the left half is red and the right
half shows the backdrop; `-- passthrough-additive` checks ADDITIVE adds the
backdrop to the red, and `-- passthrough-inverted` sends the alphas inverted
(`XR_EXT_composition_layer_inverted_alpha`). With `XRMIMIC_TEST_SNAPSHOT`
they open no camera unless `XRMIMIC_PASSTHROUGH_CAMERA` names one, so the
picture does not depend on it.
`-- mask` turns the window's Mask on, sends the blue projection layer alone,
asks the runtime for each eye's line loop (`xrGetVisibilityMaskKHR`) and
checks a grid of points: blue inside the loop, dimmed to 40% outside it.
`-- scalebias` chains `XrCompositionLayerColorScaleBiasKHR` on quad A (scale
(0.5, 1, 1, 1), bias (0, 0, 0.5, 0): its yellow and red become (128, 255, 128)
and (128, 0, 128)) and on the projection layer (blue to (64, 0, 128)).
`-- equirect1` sends the equirect band as an `XR_KHR_composition_layer_equirect`
(v1) layer, its angles turned into a scale and bias, and runs the same checks:
it must land where the equirect2 layer does.
`msaa` added to any mode makes every swapchain
but the cube map 4x MSAA, colour and depth, and the same checks must pass.

Quad views (`XR_VARJO_quad_views`) have a fake Varjo app of their own:

```powershell
$env:XRMIMIC_TEST_SNAPSHOT = "$env:TEMP\quad-views.bmp"; cargo run --release -p xrmimic-runtime --example quad_views_client
```

It picks the Varjo XR-4 preset (`XRMIMIC_DEVICE=varjoxr4` unless set),
checks the API (the quad configuration listed only with the extension
enabled, four views with the focus views' own size, four located views at
the eyes' poses with 40% of the tangents, centred; a three-view layer
refused), begins a PRIMARY_QUAD_VARJO session and renders the context views
red over yellow (left) and green over cyan (right), and the focus views
magenta (left) and blue (right) with a white border one texel wide. From the
window's snapshot it checks the inset colour in the middle of each eye,
inside the focus field of view, and the context colours around it.

The scene's `-- depthview [flipdepth]` test photographs the Depth view after
4 s (`XRMIMIC_TEST_SNAPSHOT_DELAY`) and checks the floor (near) is at the
bottom and the sky (far) at the top; `flipdepth` sends the depth upside down,
so it passes only if the depth check turned it over.

The scene's `-- features` test (`XRMIMIC_TEST_SNAPSHOT=<out.bmp> ... --example
scene -- features`) checks haptics (a pulse, a stop, a pulse on an input
action refused), STAGE's bounds, and that a controller put down by itself
(`XRMIMIC_TEST_HAND_PUT=x,y,z`) stays put while the head walks 3 m
(`XRMIMIC_TEST_MOVE`), past the boundary.

`tools\build-runtime.sh` rebuilds the DLL even while a Chrome holds it loaded.

## Limits

- Windows (D3D11, D3D12, Vulkan and OpenGL apps) and Linux (Vulkan; the
  headset window under Wayland or X11, headless without a display).
- The headset runs at 90 Hz (`XRMIMIC_REFRESH=72` for 72) independently of the
  desktop monitor; the window shows the newest frame at the monitor's rate.
- Passthrough: one camera for both eyes, without depth (no parallax against
  the room); Linux draws no backdrop.
- Layers drawn in the headset window: one projection layer and up to eight
  quad, cylinder, equirect and cube layers in submission order (opaque,
  premultiplied or straight alpha, per-eye visibility, colour scale and
  bias; equirect layers v1 or v2), drawn from the eye
  poses of the frame they came with. An equirect layer at infinity (radius 0
  or +inf) and every cube layer are drawn 500 m away, centred on each eye;
  cube maps use the standard Vulkan / D3D face lookup. Quad, cylinder and
  equirect layers are sampled from a mip chain the window generates from the
  layer's top mip each frame (trilinear, 8x anisotropic), so small or slanted
  layers do not alias; an app's own lower mips are not used, and cube layers
  are sampled from their top mip only. A headless Linux headset draws no
  layers (cube swapchains are accepted).
- `xrEndFrame` refuses what the specification says it must: an image rectangle
  or array index outside its swapchain, a pose that is no unit quaternion, a
  space of another session, a display time of 0, more than 16 layers.
- Depth buffers (`XR_KHR_composition_layer_depth`) are validated, traced and
  used by the Depth, Centre and Reproject views and depth-tested layers (D16,
  D24S8, D32, D32S8 formats; MSAA ones through their first sample).
- Hands are posed from curls and a pinch, not tracked motion; no hand meshes
  (`XR_FB_hand_tracking_mesh`).
- MSAA swapchains: 2x and 4x where the device supports the format (resolved
  for the window and the captures; no MSAA cube maps or mip chains).
- A controller moved by itself keeps its pose until R; the gamepad does not move it.
- `XRMIMIC_TEST_*` variables exist for the smoke check only.

## Layout

- `crates/xrmimic-core`: platform-neutral math, device profile, frame pacing,
  simulated user and binding paths.
- `crates/xrmimic-runtime`: the runtime DLL: the OpenXR entry points
  (`api.rs`, `input.rs`, `handtrack.rs`), the graphics backends (`d3d.rs`,
  `vk.rs`, `vkd3d.rs`, which takes a Vulkan app's frames on to D3D11 on
  Windows, `d3d12.rs`, which does the same for D3D12 apps, and `opengl.rs`
  for OpenGL apps), and the simulated headset behind `headset.rs` (the
  simulated user's thread and the window, whose interface is in `glass/`). The
  OpenXR side reaches the headset only through `headset.rs`. `control.rs` is the control API (its
  operations are plain functions over JSON), `script.rs` the test scripts
  that call them, `record.rs` the recordings.
- `crates/xrmimic-server`: the headset in a process of its own. The pipe
  and its messages are in `pipe.rs` (the Linux socket and its file
  descriptors in `pipe/unix.rs`), the app's side in `remote.rs`, and the
  server's side in `server.rs`.
- `crates/xrmimic-ui`: the kit the headset window's interface and the selector
  are drawn with: theme, controls and text editing, which build anywhere, the
  renderer (`gpu.rs`, with compushady), the input of a compushady window
  (`app.rs`), and the Windows settings it follows (`sys.rs`: animations,
  transparency, the dark title bar).
- `crates/xrmimic-launch`: the out-of-sandbox helper.
- `crates/xrmimic-select`: the runtime selector (window and command line; the
  window is compushady's on Windows and Linux, as the headset window is);
  the runtime list and registry code it shares with the headset window are in
  `crates/xrmimic-runtime/src/runtimes.rs`.
- `crates/xrmimic-minimal`: the smallest runtime that only advertises itself.
- `assets`: the logo (SVG, light and dark) and `xrmimic.ico`, which the
  selector and the headset window use.

## License

MIT OR Apache-2.0, at your option. The packages also hold
`THIRD-PARTY-LICENSES.txt`, the licences of the crates linked in
(`tools/notices.py` writes it).
