// Checks: a session started on the Valve Index preset: the page reads the
// valve-index profile (5 buttons), the Index's wider field of view and eye size.
// app: chrome
// env: XRMIMIC_DEVICE=index
import "lib/webprobe" as web;
web::start();
expect(state().device.preset == "index", "Index: " + state().device.preset);
expect(eye_size() == state().device.eye_size, "the Index's eye size: " + eye_size());
for eye in ["left", "right"] {
    expect(web::rgb(eye, "profile")[0] == web::profile_code("valve-index"), eye + ": valve-index: " + web::rgb(eye, "profile"));
}
expect(web::reads("left", "views", [100, 103, 126]), "the Index's 103 degrees: " + web::rgb("left", "views"));
expect(web::reads("left", "gamepad", [100, 80, 0]), "5 buttons, 4 axes: " + web::rgb("left", "gamepad"));
controller("right", #{trigger: 1.0, a: true});
frames(2);
expect(web::rgb("right", "trigger")[0] == 250 && web::rgb("right", "buttons")[0] == 250, "trigger and A: " + web::rgb("right", "trigger") + web::rgb("right", "buttons"));
