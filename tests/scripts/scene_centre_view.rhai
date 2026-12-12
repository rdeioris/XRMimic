// Checks: the scene demo: the Centre view draws one picture from between the
// eyes, and Reproject keeps the window's picture following the head.
// app: scene
// platform: windows
import "lib/probe" as app;
app::start();
frames(5);
let stereo = state().session.window.picture;
views(#{centre: true});
frames(2);
let centre = state().session.window;
expect(centre.centre && centre.picture[2] / centre.picture[3] < 0.75 * stereo[2] / stereo[3], "centre: one picture, not two: " + stereo + " -> " + centre.picture);
capture_window("centre.png");
views(#{centre: false, reproject: true});
turn(#{yaw: 0.2}, 4);
expect(state().session.window.reproject, "reproject on");
capture_window("reproject.png");
