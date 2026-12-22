# Releasing Locruss (maintainer guide)

Plain steps for publishing new versions, so users get them through **Settings → Updates**.

## How it works, in one picture

```
You push code to GitHub   →  nothing changes for users (the code is just stored)

You push a version tag    →  GitHub builds the installer in the cloud, signs it,
(e.g. v0.2.0)                and creates a DRAFT release

You click "Publish"       →  it becomes the latest release

A user clicks             →  Locruss downloads it, checks the signature,
"Check for updates"          installs it and restarts (chats and models are kept)
```

Normal pushes are always safe: users only get what you explicitly publish.

---

## One-time setup (done; kept for reference)

1. **Repository address.** `src-tauri/tauri.conf.json` → `plugins.updater.endpoints` points at
   `https://github.com/Pereira3/Locruss/releases/latest/download/latest.json`. If the repository ever moves or is
   renamed again, change it there (a placeholder containing `OWNER/REPO` switches updates off).
2. **Make the repository public** (GitHub → Settings → General → Danger Zone → Change visibility), so users can
   download releases without logging in.
3. **Give GitHub the update key, behind your approval.**
   - GitHub → your repository → **Settings → Environments → New environment**, name it `release`.
   - Tick **Required reviewers** and add yourself. From then on, every release build waits for you to click
     **Approve** before anything is signed.
   - Under **Deployment branches and tags**, choose **Selected branches and tags** and add the tag rule `v*`, so
     only version tags (and manual runs from them) can use the key.
   - In that environment, **Add environment secret**: name `TAURI_SIGNING_PRIVATE_KEY`; value: open
     `C:\Users\<you>\.locruss\updater.key` in Notepad and paste everything.
   - If you had added the key as a **repository** secret (Settings → Secrets and variables → Actions), delete that
     copy: only the environment secret is protected by your approval.
   - Turn on **two-factor authentication** for your GitHub account (GitHub → Settings → Password and
     authentication): your account is what ultimately protects releases.
4. **Optional:** delete the key file from your PC. GitHub now keeps the only copy (encrypted; nobody, including
   you, can read it back, but the release build can use it). **You don't need to back it up.**
5. **Git e-mail privacy.** Every commit records an e-mail address, visible to anyone on a public repository.
   Use GitHub's private address: GitHub → Settings → Emails → tick *Keep my email address private*, copy the
   `…@users.noreply.github.com` address shown there, then in the project folder run:
   `git config user.email "<that address>"` and `git config user.name "<your name>"`.

## Publishing a new version

The version number lives only in `package.json`.

1. Commit your changes.
2. Run `npm version patch` (0.2.0 → 0.2.1) or `npm version minor` (0.1.3 → 0.2.0).
   This updates `package.json`, makes a commit and creates the tag, for example `v0.2.0`.
3. Run `git push --follow-tags`.
4. GitHub → **Actions → Release**: the run waits for your approval. Click **Review deployments → Approve**.
   It has two jobs, Windows first and then Linux, and **each asks for its approval**: approve the second
   one when the first has finished.
5. Wait until both are done (~25–30 minutes), then open GitHub → **Releases**. A draft "Locruss v0.2.0" is
   there with the Windows installer (`_x64-setup.exe`), the Linux files (`.AppImage`, `.deb`) and
   `latest.json`, the list the app's update check reads. Before publishing, open `latest.json` and check it
   names both `windows-x86_64` and `linux-x86_64`: only then do both systems see the update. Then click
   **Publish release**.

**If the Linux job fails,** the draft still holds a complete Windows release: it can be published as it is
(Linux users then simply see no update), or the Linux job re-run from the run's page. **To build the Windows
part again after the Linux job has finished, delete the draft release first and run both jobs again**: a
Windows job run on its own would leave the Linux entry of `latest.json` pointing at a file that was replaced.

**What the app shows as "what is new"** when it offers an update is not the text you edit on the release
page: it is the `releaseBody` line in `.github/workflows/release.yml` (the same line in both jobs; keep the
two identical). To describe a version there, edit that line before tagging.

**That line always keeps its last sentence, for people still on Lychnos** (the app's name up to 0.1.3). Their
app shows "Lychnos X is available" with that text, whichever version is newest:
*"Lychnos is now Locruss: the update asks before it changes anything, keeps all your chats, models and
settings, and lets you go back."*

**The carry-over from Lychnos stays in the code** (`src-tauri/src/rebrand.rs`, the `OLD_*` names in
`paths.rs`, the "Lychnos is now Locruss" dialog, the shortcut step in `src-tauri/windows/hooks.nsh`).
A Lychnos install always updates straight to the newest version, never through the ones in between, so
removing it from a later version would strand those users.

**The repository must keep the name `Locruss`, and no new repository may be called `Lychnos`:** installed
copies of Lychnos look for updates at the old address, which GitHub redirects only while that name is unused.

**Re-running a failed release:** GitHub → Actions → Release → **Run workflow**, and in "Use workflow from" pick
the **tag** (e.g. `v0.1.3`), not `main`: the signing key is only available to version tags.

If the build fails, GitHub → Actions → the red run shows the error.

## Developing on another PC

You don't need the key. Clone the repository, install the tools (see README → For developers), develop, build,
run and push as usual. Releases are signed in the cloud with the GitHub secret.
Local builds (`npm run build`) work without the key; they just aren't signed for updates.

## Questions

**What is the key?** A pair of matching keys created on the developer's PC with `npx tauri signer generate`
(not issued by any company). The *private* key (in the GitHub secret) signs each release. The *public* key
(in `tauri.conf.json`, safe to publish) is built into the app, which refuses any update not signed with the
private key. So a tampered download, or a fake file planted on a release page, is rejected by every user's app.

**What it does not protect against:** someone who takes over your GitHub account (or gets write access to the
repository) could change the code and run the release build, which signs with the key stored there. That's why
the setup asks for **two-factor authentication** and **your approval in the `release` environment** before every
signed build, and why releases are created as drafts you publish yourself.

**What if the key is lost** (e.g. the secret was deleted)? Nothing breaks and no data is lost:
1. Run `npx tauri signer generate --ci -w %USERPROFILE%\.locruss\updater.key --force`.
2. Put the new `.pub` file's contents in `tauri.conf.json` → `plugins.updater.pubkey`, and the new private key
   in the GitHub secret.
3. Publish a release. Users on older versions can't verify it, so they download and run the new installer once
   from the Releases page; from then on, in-app updates work again.
