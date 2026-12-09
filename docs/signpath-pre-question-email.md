# Pre-application questions for SignPath Foundation (draft, to be sent by the owner)

- **To:** `support@signpath.io` (the address SignPath lists for "first interactions or single
  requests" on https://about.signpath.io/support; the Foundation site publishes no separate
  address. Checked 2026-12-07.)
- **From:** the owner, from the address he will later use in the application form. **Decide
  which name and address to use before sending:** this email shows that address to SignPath, and
  the application form requires First Name, Last Name and Email. The project rule is to keep the
  personal identity separate from `pulso-stack`, so this is the owner's choice, not a detail.
- **When:** now. It does not need a release to exist. Before sending, check that the two links
  below open.
- Fill in the two placeholders in the signature, written as **[NAME: ...]** and
  **[EMAIL: ...]** (square brackets, so they stay visible in GitHub's rendered view). Nothing
  else in the text is personal.
- Question 1 says multi-factor authentication is enabled on the GitHub account: confirm that it
  really is on for `pulso-stack` before sending (it is an open item in the M0 repo settings).

---

**Subject:** Questions before applying to SignPath Foundation - Pulso (github.com/pulso-stack/pulse)

Hello,

I maintain Pulso, a small MIT-licensed open source project, and I would like to apply for
SignPath Foundation code signing once it qualifies. Before I apply I have four short questions,
so that I prepare the project correctly and do not waste your time with an application that
cannot be accepted.

**The project**

- Repository and home page: https://github.com/pulso-stack/pulse
- Code signing policy: https://github.com/pulso-stack/pulse/blob/main/CODE_SIGNING.md
- License: MIT

Pulso turns an old Android phone into a live hardware monitor for a PC. A small program on the
computer serves one read-only page on localhost (clock, CPU, memory, GPU, network, disks), and
the phone, connected by USB, displays it through `adb reverse`. There is no account, no telemetry
and no cloud service. The current version is written in PowerShell; it is being rewritten in Rust
as a tray application for non-technical users, built only in GitHub Actions on GitHub-hosted
runners, from tags, with SLSA provenance and an SBOM for each release.

The code signing policy linked above still describes the current PowerShell version. It will be
replaced by the text for the Rust version before I apply; my questions are about that version.

**Questions**

1. **One-person project.** I am the only maintainer, so I would be author, reviewer and approver
   at the same time. Multi-factor authentication is enabled on the GitHub account and would be on
   SignPath. The updated code signing policy will state this openly. Is a single-maintainer
   project acceptable?

2. **Self-installing single executable.** On Windows the release is one file,
   `Pulso-X.Y.Z-Windows-Setup.exe`. The same executable is the installer, the application and the
   uninstaller: when started outside its install folder it asks for confirmation and copies
   itself to the user's profile (no administrator rights); `--uninstall` removes everything. The
   reason is that every file that runs is then covered by the one signature, and nothing unsigned
   is ever extracted. The artifact configuration would be a zip (the GitHub Actions artifact)
   containing that one PE file, with product name and version enforced. Is this form acceptable?

3. **"Already released in the form that should be signed".** I plan to publish
   `v0.1.0-beta.1` as a public GitHub pre-release: the same single executable, unsigned, built by
   the same workflow. Does such a pre-release satisfy this condition, so that `v0.1.0` can be the
   first signed release? Or do you need a normal (non-pre-release) unsigned release first?

4. **Runtime download of Android platform-tools.** Pulso needs Google's `adb` to talk to the
   phone. Google's license does not allow redistributing it, so Pulso does not bundle it. If no
   adb is found on the computer, the app asks the user for consent (with a link to Google's
   terms) and then downloads the official platform-tools archive from `dl.google.com`, checks it
   against a SHA-256 value that is fixed in the source code, and keeps it in the user's profile.
   Nothing by Google is in the repository, in the release, or in the file submitted for signing.
   Is this acceptable under the "no proprietary code" condition? This download is the only
   network request made by Pulso's own code, and the updated policy page will say so.

I also understand that you look at a project's reputation. Pulso is new; if there is a minimum
you expect before an application makes sense, I would be grateful to know it.

Thank you for running this program for open source projects.

Best regards,
**[NAME: the name you decided to use, see the note at the top]**
Maintainer of Pulso - https://github.com/pulso-stack/pulse
**[EMAIL: contact address]**

---

## Notes for the owner (not part of the email)

- Questions 1-4 are the open points of plan section 8 (row S2), section 6.4 and Q5. The last
  paragraph is added because the application form has a required "Reputation" field and both
  2026 first-hand reports found were asked for third-party references
  (`spikes/store/NOTES.md`, part d).
- Their conditions say they "generally don't discuss policy"; the email asks how to comply, it
  does not argue. Keep replies in that tone.
- If the answer to question 3 is "no": publish `v0.1.0-beta.N` again as a normal release, still
  unsigned (already the fallback in the owner decisions of 2026-12-07).
- Milestone M10 replaces `CODE_SIGNING.md` with the Rust-era text (single maintainer, one signed
  exe, privacy section); the link stays the same. If the email is sent **after** M10 is merged,
  change the paragraph under "The project" to say the linked policy already describes the Rust
  version, and put questions 1 and 4 in the present tense. If it is sent before, keep it as is.
- A former question 5 (where to commit the `github-build-policies` / `github-scm-policies` file)
  was removed: SignPath documents it. A pipeline policy is created in SignPath "with either an
  internal definition, i.e. YAML pasted in the web interface or an external definition stored in
  a source code repository", and is attached per signing policy with level Log or Enforce
  (https://docs.signpath.io/pipeline-policies, read 2026-12-07). No repository path is mandated.
  Who sets it for Foundation projects is not documented; ask only after acceptance, during
  onboarding.
- Question 4 claims one network request for Pulso's **own code** only. What the WebView2 runtime
  and `adb` transfer on their own is not measured yet (the Privacy section of `CODE_SIGNING.md`
  says a measurement is planned before `0.1.0`).
- Question 2 matches plan 6.4: the artifact configuration is
  `<zip-file><pe-file .../></zip-file>` because `github-artifact-id` submits a zip.
