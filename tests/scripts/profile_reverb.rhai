// Checks: the Reverb G2 preset: the HP Mixed Reality profile
// (XR_EXT_hp_mixed_reality_controller); its buttons and stick work.
// app: probe
// env: XRMIMIC_DEVICE=reverbg2
import "lib/probe" as probe;
probe::start();
expect(profile() == "/interaction_profiles/hp/mixed_reality_controller", "the HP profile: " + profile());
expect(probe::cell("left", "profile")[0] == 120, "the app reads the HP profile");
controller("left", #{x: true, menu: true, thumbstick: [1.0, 0.0], squeeze: 0.7});
frames(2);
expect(probe::reads("left", "buttons", [250, 0, 250]), "X and menu: " + probe::cell("left", "buttons"));
expect(probe::cell("left", "stick")[0] == 250, "stick right");
expect(probe::cell("left", "squeeze")[0] == probe::unit(0.7), "squeeze 0.7: " + probe::cell("left", "squeeze"));
