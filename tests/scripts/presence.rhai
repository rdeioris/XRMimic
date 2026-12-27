// Checks: taking the headset off (presence(false)) unfocuses the session
// (VISIBLE) and sends XR_EXT_user_presence events (the first one when the
// session starts); putting it back focuses it.
// app: probe
import "lib/probe" as probe;
probe::start();
expect(probe::reads("left", "presence", [250, 50, 0]), "present, the session's first event: " + probe::cell("left", "presence"));
presence(false);
frames(3);
expect(state().session.state == "VISIBLE", "off the head: VISIBLE, not " + state().session.state);
expect(!state().session.user.present, "the user is away");
// Unfocused, the app still draws: its session cell says visible, not focused.
let s = probe::cell("left", "session");
expect(s[0] == 0 && s[1] == 250, "the app reads VISIBLE: " + s);
expect(probe::cell("left", "presence")[1] == 100, "a second presence event: " + probe::cell("left", "presence"));
expect(probe::cell("left", "presence")[0] == 0, "the app reads the user away");
expect(probe::cell("right", "palm")[0] == 0, "no palm pose without the focus");
presence(true);
frames(3);
expect(state().session.state == "FOCUSED", "back on: FOCUSED");
expect(probe::reads("left", "presence", [250, 150, 0]), "present again, a third event: " + probe::cell("left", "presence"));
