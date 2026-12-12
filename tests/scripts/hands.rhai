// Checks: hands(true) switches to tracked hands (XR_EXT_hand_tracking): the
// profile becomes hand_interaction_ext, all 26 joints are tracked, and a pinch
// (the trigger) closes the thumb on the index finger; hands(false) goes back.
// app: probe
import "lib/probe" as probe;
probe::start();
expect(probe::reads("right", "hands", [0, 0, 0]), "controllers: no tracked hand");
hands(true);
frames(3);
expect(state().session.hands, "hands on");
expect(profile() == "/interaction_profiles/ext/hand_interaction_ext", "the hands' profile: " + profile());
expect(probe::reads("right", "hands", [250, 0, 250]), "tracked, every joint valid, open: " + probe::cell("right", "hands"));
expect(probe::cell("right", "profile")[0] == 180, "the app reads hand_interaction_ext: " + probe::cell("right", "profile"));
controller("right", #{trigger: 1.0});
frames(3);
expect(probe::reads("right", "hands", [250, 250, 250]), "pinched: " + probe::cell("right", "hands"));
expect(probe::cell("right", "trigger")[0] == 250, "the pinch is the trigger action (pinch_ext)");
expect(probe::cell("left", "hands")[1] == 0, "the left hand is not pinching");
release("right");
hands(false);
frames(3);
expect(profile() == "/interaction_profiles/oculus/touch_controller", "back to Touch: " + profile());
expect(probe::reads("right", "hands", [0, 0, 0]), "no tracked hand");
