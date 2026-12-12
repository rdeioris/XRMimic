// Checks: device settings (as the Device tab writes them): the IPD moves the
// eyes, the eye size is the app's recommended size, bad settings are errors.
// app: probe
import "lib/probe" as probe;
probe::start();
device("ipd_mm=70\neye_width=1600\neye_height=1440");
frames(2);
let d = state().device;
expect(near(d.ipd, 0.07, 0.0001), "IPD 70 mm: " + d.ipd);
expect(d.eye_size == [1600, 1440], "eye size: " + d.eye_size);
let e = state().session.user.eyes;
expect(near(e[1].position[0] - e[0].position[0], 0.07, 0.0001), "the eyes 70 mm apart");
expect(probe::reads("left", "device", [111, 100, 90]), "the app's recommended size (and 90 Hz): " + probe::cell("left", "device"));
let msg = "";
try { device("ipd_mm=20"); } catch (err) { msg = err.to_string(); }
expect(msg.contains("out of range"), "an IPD out of range: " + msg);
msg = "";
try { device("refresh_hz=120"); } catch (err) { msg = err.to_string(); }
expect(msg.contains("unknown key"), "an unknown key: " + msg);
msg = "";
try { device("vive"); } catch (err) { msg = err.to_string(); }
expect(msg != "", "an unknown preset: " + msg);
device(#{ipd_mm: 64});
expect(near(state().device.ipd, 0.064, 0.0001), "a map of settings: " + state().device.ipd);
