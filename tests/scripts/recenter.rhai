// Checks: recenter() moves LOCAL under the head and tells the app
// (XrEventDataReferenceSpaceChangePending); with stage, STAGE moves too, and
// the user's poses, which are in it, start over.
// app: probe
// server: skip
import "lib/probe" as probe;

fn told() {
    let n = 0;
    for c in calls("xrPollEvent", 5000) {
        if c.outs.contains("REFERENCE_SPACE_CHANGE_PENDING") { n += 1; }
    }
    n
}

probe::start();
head(#{position: [1.0, 1.6, 0.0], yaw: 0.5});
frames(2);
recenter();
frames(2);
expect(told() == 1, "LOCAL changed: " + told());
expect(near(state().session.user.head.position, [1.0, 1.6, 0.0], 0.001), "STAGE stays");
recenter(#{stage: true});
frames(2);
expect(told() == 3, "LOCAL and STAGE changed: " + told());
let user = state().session.user;
expect(near(user.head.position, [0.0, 1.6, 0.0], 0.001) && near(user.yaw, 0.0, 0.001), "the head over STAGE's origin: " + user.head);
