// Checks: tracked hands with 'hand-tracking' granted: the input sources
// become hands (generic-hand-select-grasp) with 25 posed joints; a pinch
// (the trigger) brings thumb and index tips together and selects; the
// controllers come back.
// app: chrome
// features: hand-tracking
// page-expect: webprobe.granted.includes('hand-tracking') && webprobe.hands.right.selectstart === 1
import "lib/webprobe" as web;
web::start();
expect(web::reads("right", "hand", [0, 0, 0]), "controllers first: " + web::rgb("right", "hand"));
hands(true);
frames(5);
expect(profile() == "/interaction_profiles/ext/hand_interaction_ext", "the EXT hand profile: " + profile());
for eye in ["left", "right"] {
    expect(web::reads(eye, "hand", [250, 250, 0]), eye + ": a hand, 25 joints posed, open: " + web::rgb(eye, "hand"));
    expect(web::rgb(eye, "profile")[0] == web::profile_code("generic-hand-select-grasp"), eye + ": a hand profile: " + web::rgb(eye, "profile"));
}
controller("right", #{trigger: 1.0});
frames(3);
expect(web::reads("right", "hand", [250, 250, 250]), "pinched: " + web::rgb("right", "hand"));
expect(web::rgb("right", "select")[0] == 25, "the pinch selects: " + web::rgb("right", "select"));
expect(web::rgb("left", "hand")[2] == 0, "the left hand open: " + web::rgb("left", "hand"));
release("right");
hands(false);
frames(5);
expect(web::reads("right", "hand", [0, 0, 0]), "controllers again: " + web::rgb("right", "hand"));
expect(web::rgb("right", "profile")[0] == web::profile_code("oculus-touch-v3"), "Touch again: " + web::rgb("right", "profile"));
