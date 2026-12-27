// Checks: an app that stops submitting a projection layer has no picture:
// pixel() says so instead of returning the last one it drew.
// app: probe
// env: PROBE_NO_LAYER=60
import "lib/probe" as probe;
probe::start();
expect(pixel("left", 2, 2) == [16, 24, 40, 255], "a picture while it draws");
frames(80);
let shown = state().session.frames_shown;
let msg = "";
try { pixel("left", 2, 2); } catch (e) { msg = e.to_string(); }
expect(msg.contains("no projection layer"), "no picture, and why: " + msg);
frames(5);
expect(state().session.frames_shown == shown, "no frame shown since");
