// Checks: without a window (Linux, headless) only the Depth view applies; the
// other views and panels fail with a clear message.
// app: probe
// platform: linux
import "lib/probe" as probe;
probe::start();
let w = state().session.window;
expect(!w.window, "no window: " + w);
for ask in [#{centre: true}, #{panel: false}, #{tab: "calls"}, #{reproject: true}] {
    let msg = "";
    try { window(ask); } catch (e) { msg = e.to_string(); }
    expect(msg.contains("headless"), "" + ask + ": " + msg);
}
views(#{depth: true});
frames(2);
expect(state().session.window.depth, "the Depth view works");
