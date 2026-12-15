// Checks: pulling and letting go of the trigger gives the page selectstart,
// select and selectend for that hand; a pull past Chrome's threshold only.
// app: chrome
// page-expect: webprobe.hands.right.selectstart === 2 && webprobe.hands.right.select === 2 && webprobe.hands.left.selectstart === 1
import "lib/webprobe" as web;
web::start();
expect(web::reads("right", "select", [0, 0, 0]), "no events yet");
controller("right", #{trigger: 1.0});
frames(2);
expect(web::reads("right", "select", [25, 0, 0]), "selectstart: " + web::rgb("right", "select"));
release("right");
frames(2);
expect(web::reads("right", "select", [25, 25, 25]), "selectend and select: " + web::rgb("right", "select"));
controller("right", #{trigger: 0.2});
frames(2);
expect(web::reads("right", "select", [25, 25, 25]), "a light touch selects nothing: " + web::rgb("right", "select"));
controller("right", #{trigger: 1.0});
frames(2);
release("right");
frames(2);
expect(web::reads("right", "select", [50, 50, 50]), "a second select: " + web::rgb("right", "select"));
controller("left", #{trigger: 1.0});
frames(2);
release("left");
frames(2);
expect(web::reads("left", "select", [25, 25, 25]), "the left hand's own: " + web::rgb("left", "select"));
