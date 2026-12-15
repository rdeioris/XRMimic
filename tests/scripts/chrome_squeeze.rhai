// Checks: the squeeze reaches the Gamepad (buttons[1]) and its events
// (squeezestart, squeeze, squeezeend) reach the page, for that hand only.
// app: chrome
// page-expect: webprobe.hands.left.squeezestart === 1 && webprobe.hands.left.squeezeend === 1 && webprobe.hands.right.squeezestart === 0
import "lib/webprobe" as web;
web::start();
controller("left", #{squeeze: 0.5});
frames(2);
let s = web::rgb("left", "squeeze");
expect(s == [125, 250, 0], "half a squeeze: touched, not pressed: " + s);
controller("left", #{squeeze: 1.0});
frames(2);
expect(web::reads("left", "squeeze", [250, 250, 250]), "squeezed: " + web::rgb("left", "squeeze"));
expect(web::reads("left", "squeezes", [25, 0, 0]), "squeezestart: " + web::rgb("left", "squeezes"));
release("left");
frames(2);
expect(web::reads("left", "squeeze", [0, 0, 0]), "let go: " + web::rgb("left", "squeeze"));
expect(web::reads("left", "squeezes", [25, 25, 25]), "squeezeend and squeeze: " + web::rgb("left", "squeezes"));
expect(web::reads("right", "squeezes", [0, 0, 0]), "nothing on the right: " + web::rgb("right", "squeezes"));
