// Checks: the Vive Pro 2 preset: the HTC Vive profile; the wand's trackpad
// (its only 2D input, driven by the simulated stick) is the app's stick, its
// trigger and menu work, and squeeze is a click.
// app: probe
// env: XRMIMIC_DEVICE=vivepro2
import "lib/probe" as probe;
probe::start();
expect(profile() == "/interaction_profiles/htc/vive_controller", "the Vive profile: " + profile());
expect(probe::cell("left", "profile")[0] == 100, "the app reads the Vive profile");
controller("left", #{thumbstick: [-0.5, 0.5], thumbstick_click: true, menu: true, trigger: 1.0, squeeze: 1.0});
frames(2);
expect(probe::reads("left", "stick", [probe::axis(-0.5), probe::axis(0.5), 250]), "the trackpad: " + probe::cell("left", "stick"));
expect(probe::cell("left", "buttons")[2] == 250, "menu");
expect(probe::cell("left", "trigger")[0] == 250, "trigger");
expect(probe::cell("left", "squeeze")[0] == 250, "squeeze (a click)");
