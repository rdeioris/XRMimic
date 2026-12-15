// Checks: the head reaches the page's viewer pose (getViewerPose): turning
// and walking move it, and an IPD change reaches the views at once.
// app: chrome
import "lib/webprobe" as web;
web::start();
expect(web::reads("left", "head", [125, 125, 160]), "straight ahead, 1.6 m up: " + web::rgb("left", "head"));
expect(web::reads("left", "position", [125, 125, 0]), "at the origin, a real position: " + web::rgb("left", "position"));
turn(#{yaw: 0.5, pitch: -0.2}, 10);
expect(web::reads("left", "head", [web::signed(0.5), web::signed(-0.2), 160]), "turned left 0.5, down 0.2: " + web::rgb("left", "head"));
walk([0.3, 0.0, -0.4], 5);
expect(web::reads("right", "position", [web::signed(0.3), web::signed(-0.4), 0]), "walked 0.3 right, 0.4 ahead: " + web::rgb("right", "position"));
head(#{position: [0.0, 1.2, 0.0]});
frames(2);
expect(web::rgb("left", "head")[2] == web::unit(1.2 / 2.5), "crouched to 1.2 m: " + web::rgb("left", "head"));
device("ipd_mm=70");
// The device reaches Chrome's process from the server with a frame's answer.
let n = 0;
while web::rgb("left", "views")[2] != 140 && n < 10 {
    frames(1);
    n += 1;
}
expect(web::rgb("left", "views")[2] == 140, "the views 70 mm apart within 10 frames: " + web::rgb("left", "views"));
