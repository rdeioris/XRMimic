// Checks: the thumbstick reaches the Gamepad: axes[2] and axes[3] (WebXR's y
// points down: OpenXR's +1 up reads -1), its click and its touch.
// app: chrome
import "lib/webprobe" as web;
web::start();
expect(web::reads("right", "stick", [125, 125, 0]), "centred: " + web::rgb("right", "stick"));
controller("right", #{thumbstick: [0.5, -1.0]});
frames(2);
expect(web::reads("right", "stick", [web::signed(0.5), web::signed(1.0), 0]), "right half way, pulled back: " + web::rgb("right", "stick"));
controller("left", #{thumbstick: [-0.8, 0.6], thumbstick_click: true, thumbstick_touch: true});
frames(2);
expect(web::reads("left", "stick", [web::signed(-0.8), web::signed(-0.6), 250]), "left: pushed ahead and left, clicked: " + web::rgb("left", "stick"));
expect(web::rgb("left", "touches")[0] == 250, "left stick touched: " + web::rgb("left", "touches"));
release("left");
release("right");
frames(2);
expect(web::reads("left", "stick", [125, 125, 0]), "let go: " + web::rgb("left", "stick"));
