# SSH selection regression test

Run on both iPhone and iPad using **Connect** on a test SSH key. Compare
the previous build and the new build. Record each gesture separately at
an idle prompt and during output.

1. Run `echo 'alpha bravo charlie'`. Double-tap **bravo** in the output,
   extend through **charlie** with the handles and choose **Copy**. Paste
   into Notes and expect exactly `bravo charlie`. Repeat with a long press
   and **Select**.
2. Run `while sleep 1; do echo "alpha bravo charlie $(date)"; done`.
   Repeat both gestures on a recent line, waiting for several new lines
   before extending and copying. The selection and handles should remain
   usable while the text is still on screen. Stop with Ctrl-C.
3. In a fresh tmux session run `tmux set -g mouse on`. Repeat steps 1–2.
   Taps and drags should select locally. Tap the hand button to enable
   remote mouse input, then tap it again and verify local selection works.
   Turn tmux mouse mode off and retry.
4. Copy a known test word. Run `printf '\033]52;c;cmVtb3Rl\007'`.
   Paste in Notes and expect the original word, never "remote".
5. Scroll back and return to the prompt. Type a command, rotate the device
   and check that the prompt fits above the keyboard. Check Esc, Ctrl,
   Tab and arrow keys, including with an iPad hardware keyboard attached.
6. Run `printf 'original'; sleep 8; printf '\rreplaced\n'`. Select
   **original** before the sleep ends. When the line changes, the selection
   should clear instead of silently selecting **replaced**.
7. Run `echo 'see https://example.com now'`. Select **see**, then tap the
   URL with a finger. The selection should clear without opening a browser.
   Type `/usr/bin/python3` without pressing Return. Dismiss the keyboard,
   tap the path to refocus, then tap near the cursor with text on the
   clipboard. Check that the Paste menu appears. Cancel with Ctrl-C.
