// Look around and walk, with a picture at each stop: the pictures show what
// the user sees (compare them by eye, or keep them as references).

require(wait_state("FOCUSED", 30000), "the session reaches FOCUSED");
frames(30);
capture("look-0-ahead.png");
turn(#{yaw: 1.5708}, 45);          // a quarter turn left over 45 frames (half a second at 90 Hz)
frames(5);
capture("look-1-left.png");
turn(#{yaw: -3.1416}, 90);         // half a turn right
frames(5);
capture("look-2-right.png");
turn(#{yaw: 1.5708, pitch: -0.6}, 30);   // ahead again, looking down
frames(5);
capture("look-3-down.png");
turn(#{pitch: 0.6}, 30);
walk([0.0, 0.0, -1.0], 90);        // a metre forward (-z is ahead)
frames(5);
capture("look-4-walked.png");
let s = state();
expect(near(s.session.user.head.position[2], -1.0, 0.05), "the head moved a metre forward: " + s.session.user.head.position);
