// Checks: a device whose controllers are the simple controller (a device
// setting): select is the trigger, menu works, the rest reads nothing.
// app: probe
// device: controllers=/interaction_profiles/khr/simple_controller
import "lib/probe" as probe;
probe::start();
expect(profile() == "/interaction_profiles/khr/simple_controller", "the simple controller: " + profile());
expect(probe::cell("left", "profile")[0] == 160, "the app reads it");
controller("right", #{trigger: 1.0, menu: true, a: true});
frames(2);
expect(probe::cell("right", "trigger")[0] == 250, "select: " + probe::cell("right", "trigger"));
expect(probe::reads("right", "buttons", [0, 0, 250]), "menu, and no A: " + probe::cell("right", "buttons"));
