// Checks: XR_EXT_dpad_binding: the thumbstick pushed up, down, left, right
// fires the app's dpad actions (state()'s dpad and the app's dpad cells).
// app: probe
import "lib/probe" as probe;
probe::start();
let dirs = #{up: [0.0, 1.0], down: [0.0, -1.0], left: [-1.0, 0.0], right: [1.0, 0.0]};
for d in ["up", "down", "left", "right"] {
    controller("right", #{thumbstick: dirs[d]});
    frames(2);
    let st = dpad("right");
    expect(st.thumbstick[d], d + ": dpad(\"right\") " + st);
    let a = probe::cell("right", "dpad");
    let b = probe::cell("right", "dpad2");
    let got = #{up: a[0], down: a[1], left: a[2], right: b[0]};
    for k in ["up", "down", "left", "right"] {
        expect(got[k] == if k == d { 250 } else { 0 }, d + ": the app's dpad_" + k + " reads " + got[k]);
    }
}
release("right");
frames(2);
expect(!dpad("right").thumbstick.up, "released");
