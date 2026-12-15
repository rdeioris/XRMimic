// Checks: A / B (right) and X / Y (left) reach the Gamepad as buttons[4] and
// buttons[5], pressed and touched, and the thumbrest's touch as buttons[6];
// seven buttons and four axes on Touch, no right menu button.
// app: chrome
import "lib/webprobe" as web;
web::start();
for eye in ["left", "right"] {
    expect(web::reads(eye, "gamepad", [140, 80, 0]), eye + ": 7 buttons, 4 axes, no haptic actuator: " + web::rgb(eye, "gamepad"));
}
controller("right", #{a: true});
frames(2);
expect(web::reads("right", "buttons", [250, 0, 0]), "A: " + web::rgb("right", "buttons"));
expect(web::reads("right", "touches", [0, 250, 0]), "A touched with the press: " + web::rgb("right", "touches"));
controller("right", #{b: true, thumbrest_touch: true});
frames(2);
expect(web::reads("right", "buttons", [250, 250, 250]), "A, B and the thumbrest: " + web::rgb("right", "buttons"));
controller("left", #{y: true});
frames(2);
expect(web::reads("left", "buttons", [0, 250, 0]), "Y: " + web::rgb("left", "buttons"));
controller("left", #{button_lower_touch: true});
frames(2);
expect(web::reads("left", "touches", [0, 250, 250]), "X touched, Y touched: " + web::rgb("left", "touches"));
release("right");
release("left");
frames(2);
expect(web::reads("right", "buttons", [0, 0, 0]) && web::reads("left", "buttons", [0, 0, 0]), "let go");
