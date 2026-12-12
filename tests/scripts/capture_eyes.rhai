// Checks: capture() writes both eyes side by side (a PNG), eye_size() is the
// app's swapchain size, and pixel() reads the app's own colours exactly.
// app: probe
// file: eyes.png
import "lib/probe" as probe;
probe::start();
expect(eye_size() == [256, 256], "256 x 256 eyes: " + eye_size());
expect(pixel("left", 2, 2) == [16, 24, 40, 255], "the background, exactly: " + pixel("left", 2, 2));
expect(pixel(0, 2, 2) == pixel("left", 2, 2), "eye 0 is the left eye");
let path = capture("eyes.png");
expect(path.ends_with("eyes.png"), "written: " + path);
let msg = "";
try { pixel("left", 300, 2); } catch (e) { msg = e.to_string(); }
expect(msg != "", "a pixel outside the eye is an error: " + msg);
