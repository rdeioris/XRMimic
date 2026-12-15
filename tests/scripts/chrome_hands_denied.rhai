// Checks: tracked hands without the 'hand-tracking' feature: XRMimic's
// hands still drive the input sources (generic-hand-select-grasp; a pinch
// selects), but the page gets no XRHand.
// app: chrome
// page-expect: !webprobe.granted.includes('hand-tracking')
import "lib/webprobe" as web;
web::start();
hands(true);
frames(5);
expect(web::rgb("right", "hand")[0] == 0, "no XRHand: " + web::rgb("right", "hand"));
expect(web::rgb("right", "profile")[0] == web::profile_code("generic-hand-select-grasp"), "a hand's profile all the same: " + web::rgb("right", "profile"));
controller("right", #{trigger: 1.0});
frames(3);
expect(web::rgb("right", "select")[0] == 25, "the pinch still selects: " + web::rgb("right", "select"));
