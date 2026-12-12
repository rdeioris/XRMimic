// Checks: a device without eye tracking (Quest 2) does not offer
// XR_EXT_eye_gaze_interaction, so the app has no gaze; eyes() still turns the
// simulated eyes.
// app: probe
import "lib/probe" as probe;
probe::start();
expect(!state().device.extensions.contains("XR_EXT_eye_gaze_interaction"), "Quest 2: no eye gaze extension");
eyes(#{yaw: 0.3});
frames(2);
expect(probe::reads("left", "gaze", [0, 125, 125]), "the app has no gaze: " + probe::cell("left", "gaze"));
expect(near(state().session.user.gaze.yaw, 0.3, 0.0001), "the user's eyes turned all the same");
