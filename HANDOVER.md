# Handover: automatic updates on Windows

The updater is written and on the `auto-update` branch. A build that said it was 0.4.2 has updated itself to the real 0.4.3 on Windows. There is no pre-release yet. Delete this file before merging to `main`.

## How it works

1. **Check:** 30 seconds after start, then once a day. Without a connection it tries again every hour.
2. **Download:** the newest full release is downloaded in the background, next to the exe. It is thrown away if its SHA-256 checksum doesn't match. If the release is withdrawn, the next check deletes the download.
3. **Apply:** at the next start, or when **Restart to update** is picked in the tray menu. The exe keeps its path and file name, because "Start with Windows" points at them. The checksum is checked again first. If the new version can't be launched, the old one is put back and keeps running, and that version is not tried again.
4. **Turn off:** clear **Update automatically** in the settings and click **Save**. It is on by default.

The downloaded version, its checksum and a version that failed to launch are kept in `update.json`, next to the settings file. To try a failed version again, delete that file.

The logic is in `src/update.rs`, the Windows download in `src/http.rs`, and the timer and restart in `src/app.rs`.

## What was checked

On Windows:

- All 182 tests pass, including swapping an exe while it runs and the real download from GitHub.
- A build that said it was 0.4.2 downloaded 0.4.3 from GitHub and installed it at the next start. The exe matched the published checksum.
- The same update through **Restart to update** in the tray menu.
- `scripts/smoke.ps1`: every check passes except "back in Alt+Tab after exit". On the PC used, the script reads an empty Alt+Tab list, with the published 0.4.3 too. So "hidden from Alt+Tab while managed" proves nothing there either.
- A test build with a broken update went back to the old version and kept running.
- The **Update automatically** checkbox stays clear of the **Save** button at the smallest window size.

## Still to check on Windows

Close Airquake first, because only one copy can run at a time.

- [ ] That the **Update automatically** checkbox is saved
- [ ] Staying quiet when offline, and showing a notification for failures that matter

## Build it on Windows

This needs Git, Rust and MinGW-w64. The `rustup` line changes the default Rust toolchain on that PC.

```bash
git clone -b auto-update https://github.com/dewbjorn/airquake
cd airquake
rustup default stable-x86_64-pc-windows-gnu
cargo test --locked
cargo build --release --locked
```

The exe is `target\x86_64-pc-windows-gnu\release\airquake.exe`.

This build is numbered 0.4.3, the same as the latest release, so **it won't find an update**. To see a real one, set `version` in `Cargo.toml` to `0.4.2` and build without `--locked`. It should then update itself to 0.4.3. Don't commit that change.

## Watch out for

- **Don't push a `v0.4.4` tag from this branch as it is.** The release workflow would publish it as a full release and make it "Latest".
- **Test an update to 0.4.3 with a separate settings file.** Set `AIRQUAKE_CONFIG` to the path of a file that contains `{"apps":[]}`. This branch adds `auto_update` to the settings file, and 0.4.3 then refuses to read it. That happens on **Save**, when a managed window is resized or moved to another monitor, and when there is no settings file yet. Deleting that entry fixes it.
- **Use plain `x.y.z` version numbers.** The updater can't read names like `0.4.4-beta.1`, and a build with such a version crashes.
- **Pre-releases are never offered as updates.** The updater only looks at GitHub's latest full release.
- **The checksum comes from GitHub too.** It catches broken downloads, not a hijacked GitHub account.
- **A version that starts and then crashes is not rolled back.** Only a failed launch is. The old exe stays next to the new one as `<exe name>.replaced-by-update` until the new version has run for 30 seconds.
- **Withdrawing a release isn't instant.** A PC that downloaded it still installs it if Airquake restarts before its next daily check.
- **Version 0.4.3 and older can't update themselves.** The first release with the updater has to be downloaded by hand.

## Publishing a pre-release

The push of the workflow change below was refused, because the GitHub login lacked the `workflow` permission. `gh auth refresh -h github.com -s workflow` adds it, and has to be approved in the browser.

The change runs the Windows tests when `auto-update` is pushed, builds an exe that says it is 0.4.2 so it finds an update, and marks tagged releases as pre-releases.

1. Apply the change, commit it and push `auto-update`.
2. Wait for the tests to pass. The update test exe is then on the run's page, as `airquake-update-test`.
3. Set the version to 0.4.4 in `Cargo.toml` and `Cargo.lock`, commit it as `Release 0.4.4`, and push it with the tag `v0.4.4`.
4. Undo the workflow change before merging to `main`. Otherwise every later release is a pre-release, and nobody is offered an update.

```diff
diff --git a/.github/workflows/release.yml b/.github/workflows/release.yml
index 101757b..fc57ee3 100644
--- a/.github/workflows/release.yml
+++ b/.github/workflows/release.yml
@@ -3,7 +3,7 @@ name: release
 on:
   push:
     # main runs seed the cache: tag runs can only restore caches saved on the default branch
-    branches: [main]
+    branches: [main, auto-update]
     tags: ['v*']
 
 permissions:
@@ -42,8 +42,29 @@ jobs:
 
       - run: cargo test --locked
 
+      - run: cargo test --locked the_latest_release_downloads_and_matches_its_checksum -- --ignored
+        if: github.ref == 'refs/heads/auto-update'
+
       - run: cargo build --release --locked
 
+      # 0.4.4 has no newer release to update to, so this build claims to be older than 0.4.3
+      - name: Build an exe that finds an update
+        if: github.ref == 'refs/heads/auto-update'
+        run: |
+          cp Cargo.toml Cargo.lock "$RUNNER_TEMP"
+          sed -i '0,/^version = .*/s//version = "0.4.2"/' Cargo.toml
+          cargo build --release --target-dir target
+          mkdir update-test
+          cp target/x86_64-pc-windows-gnu/release/airquake.exe update-test/airquake-update-test.exe
+          cp "$RUNNER_TEMP/Cargo.toml" "$RUNNER_TEMP/Cargo.lock" .
+
+      - uses: actions/upload-artifact@v4
+        if: github.ref == 'refs/heads/auto-update'
+        with:
+          name: airquake-update-test
+          path: update-test/airquake-update-test.exe
+          if-no-files-found: error
+
       - name: Publish release
         if: startsWith(github.ref, 'refs/tags/')
         env:
@@ -51,4 +72,4 @@ jobs:
         run: |
           asset="airquake-$GITHUB_REF_NAME.exe"
           cp target/x86_64-pc-windows-gnu/release/airquake.exe "$asset"
-          gh release create "$GITHUB_REF_NAME" "$asset" --title "$GITHUB_REF_NAME" --generate-notes
+          gh release create "$GITHUB_REF_NAME" "$asset" --title "$GITHUB_REF_NAME" --generate-notes --prerelease
```
