// Checks: what state().device says of the device: name, preset, vendor,
// refresh rates, eye height, field of view (mirrored between the eyes), the
// extensions offered.
// app: probe
import "lib/probe" as probe;
probe::start();
let d = state().device;
expect(d.preset == "quest2" && d.name.contains("Quest"), "Quest 2: " + d.name);
expect(d.vendor_id == 10291, "Meta's vendor id: " + d.vendor_id);
expect(d.refresh_rates == [72.0, 90.0, 120.0] && d.refresh_hz == 90.0, "72, 90 and 120 Hz, at 90: " + d.refresh_rates);
expect(d.eye_height_m == 1.6, "eye height 1.6 m");
expect(near(d.fov[0][0], -d.fov[1][1], 0.0001) && near(d.fov[0][2], d.fov[1][2], 0.0001), "the right eye mirrors the left: " + d.fov);
expect(d.extensions.contains("XR_EXT_hand_tracking") && d.extensions.contains("XR_KHR_composition_layer_depth"), "hand tracking and depth offered");
expect(d.controllers == "/interaction_profiles/oculus/touch_controller", "Touch controllers");
