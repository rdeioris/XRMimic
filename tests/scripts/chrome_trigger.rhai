// Checks: the trigger reaches the Gamepad (buttons[0]: value, touched,
// pressed) on each hand; a touch alone, a light pull, a full pull.
// app: chrome
import "lib/webprobe" as web;
web::start();
expect(web::reads("right", "trigger", [0, 0, 0]), "at rest: " + web::rgb("right", "trigger"));
controller("right", #{trigger_touch: true});
frames(2);
expect(web::reads("right", "trigger", [0, 250, 0]), "touched, not pulled: " + web::rgb("right", "trigger"));
controller("right", #{trigger: 0.4});
frames(2);
expect(web::reads("right", "trigger", [100, 250, 0]), "a 0.4 pull, not pressed: " + web::rgb("right", "trigger"));
controller("right", #{trigger: 1.0});
frames(2);
expect(web::reads("right", "trigger", [250, 250, 250]), "a full pull, pressed: " + web::rgb("right", "trigger"));
expect(web::reads("left", "trigger", [0, 0, 0]), "the left hand untouched: " + web::rgb("left", "trigger"));
controller("left", #{trigger: 0.7});
frames(2);
expect(web::reads("left", "trigger", [175, 250, 250]), "the left trigger at 0.7: " + web::rgb("left", "trigger"));
release("right");
frames(2);
expect(web::reads("right", "trigger", [0, 0, 0]), "let go: " + web::rgb("right", "trigger"));
