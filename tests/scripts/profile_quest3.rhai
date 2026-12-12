// Checks: the Quest 3 preset (XRMIMIC_DEVICE=quest3) offers Touch Plus
// (XR_META_touch_controller_plus), and the app gets that profile.
// app: probe
// env: XRMIMIC_DEVICE=quest3
import "lib/probe" as probe;
probe::start();
expect(state().device.preset == "quest3", "Quest 3");
expect(profile() == "/interaction_profiles/meta/touch_controller_plus", "Touch Plus: " + profile());
expect(probe::cell("left", "profile")[0] == 40, "the app reads Touch Plus: " + probe::cell("left", "profile"));
controller("right", #{trigger: 1.0, a: true});
frames(2);
expect(probe::cell("right", "trigger")[0] == 250 && probe::cell("right", "buttons")[0] == 250, "trigger and A work");
