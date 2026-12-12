// Checks: the Valve Index preset: its controllers' profile, eye size and
// refresh rates; trigger, A and the thumbstick reach the app.
// app: probe
// env: XRMIMIC_DEVICE=index
import "lib/probe" as probe;
probe::start();
let d = state().device;
expect(d.preset == "index", "Index");
expect(profile() == "/interaction_profiles/valve/index_controller", "the Index profile: " + profile());
expect(probe::cell("left", "profile")[0] == 80, "the app reads the Index profile");
expect(d.refresh_rates.contains(144.0), "144 Hz offered: " + d.refresh_rates);
let dev = probe::cell("left", "device");
expect(dev[1] == d.eye_size[0] / 16 && dev[2] == d.eye_size[1] / 16, "the app's recommended size is " + d.eye_size + ": " + dev);
controller("right", #{trigger: 0.5, a: true, thumbstick: [0.0, 1.0]});
frames(2);
expect(probe::reads("right", "trigger", [125, 250, 0]), "trigger: " + probe::cell("right", "trigger"));
expect(probe::cell("right", "buttons")[0] == 250, "A");
expect(probe::cell("right", "stick")[1] == 250, "stick up");
