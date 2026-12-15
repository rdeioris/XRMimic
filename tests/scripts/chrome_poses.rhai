// Checks: the controllers' grip and target ray poses reach the page
// (gripSpace, targetRaySpace): at rest beside the user, put down at a pose,
// and following the head when given back.
// app: chrome
import "lib/webprobe" as web;
web::start();
expect(web::reads("right", "grip", [web::signed(0.18), web::unit(1.25 / 2.5), web::signed(-0.35)]), "right grip at rest: " + web::rgb("right", "grip"));
expect(web::reads("left", "grip", [web::signed(-0.18), web::unit(1.25 / 2.5), web::signed(-0.35)]), "left grip at rest: " + web::rgb("left", "grip"));
expect(web::rgb("right", "ray")[0] == 250, "a target ray: " + web::rgb("right", "ray"));
put("right", #{position: [0.2, 1.0, -0.5], orientation: [0.0, 0.0, 0.0, 1.0]});
frames(2);
expect(web::reads("right", "grip", [web::signed(0.2), web::unit(1.0 / 2.5), web::signed(-0.5)]), "put down: " + web::rgb("right", "grip"));
expect(web::reads("right", "ray", [250, 125, 125]), "the ray straight ahead: " + web::rgb("right", "ray"));
// Turned 0.5 rad left about +Y.
put("right", #{position: [0.2, 1.0, -0.5], orientation: [0.0, 0.2474, 0.0, 0.9689]});
frames(2);
expect(web::reads("right", "ray", [250, web::signed(0.5), 125]), "the ray turned left: " + web::rgb("right", "ray"));
put("right", ());
frames(2);
expect(web::reads("right", "grip", [web::signed(0.18), web::unit(1.25 / 2.5), web::signed(-0.35)]), "back in the hand: " + web::rgb("right", "grip"));
