// Checks: eyes() turns the eyes (XR_EXT_eye_gaze_interaction, Quest Pro): the
// app's gaze pose follows, yaw and pitch.
// app: probe
// env: XRMIMIC_DEVICE=questpro
import "lib/probe" as probe;
probe::start();
require(state().device.extensions.contains("XR_EXT_eye_gaze_interaction"), "Quest Pro offers eye gaze");
expect(probe::reads("left", "gaze", [250, 125, 125]), "the gaze is valid, straight ahead: " + probe::cell("left", "gaze"));
eyes(#{yaw: 0.3, pitch: -0.2});
frames(2);
expect(near(state().session.user.gaze.yaw, 0.3, 0.0001), "the user's gaze yaw");
expect(probe::reads("left", "gaze", [250, probe::axis(0.3), probe::axis(-0.2)]),
       "the app reads yaw 0.3 (to the left), pitch -0.2 (down): " + probe::cell("left", "gaze"));
eyes(#{yaw: -0.5, pitch: 0.4});
frames(2);
expect(probe::reads("right", "gaze", [250, probe::axis(-0.5), probe::axis(0.4)]), "right and up: " + probe::cell("right", "gaze"));
