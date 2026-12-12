// Checks: the app's grip poses: each hand's marker is drawn where its grip
// projects, the left hand left of the right one, below the eyes.
// app: probe
import "lib/probe" as probe;
probe::start();
for eye in ["left", "right"] {
    let l = probe::find(eye, probe::marker("left"));
    let r = probe::find(eye, probe::marker("right"));
    require(l != () && r != (), "both markers in the " + eye + " eye");
    expect(l[0] < r[0], eye + " eye: left hand to the left: " + l + " " + r);
    expect(l[1] > 128 && r[1] > 128, eye + " eye: below the middle: " + l + " " + r);
}
