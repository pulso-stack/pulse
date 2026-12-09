# Spike S4 - Windows signing routes other than "wait for SignPath"

Research only, no code. Date of every check: **2026-12-07**. Nothing here was run or compiled.
Each claim carries its source; anything not confirmed by a primary source today is marked
**UNVERIFIED**. Feeds plan section 9 (risk 1) and section 10 (Q4, Q5).

## Summary

| Route | Free? | Open to an individual in Brazil? | Unattended CI? | Runs under Smart App Control (SAC)? | Fits the single-exe design? |
|---|---|---|---|---|---|
| (a) Microsoft Store, MSIX | **Yes** (registration fee waived, signing by Microsoft) | **Probably yes** ("nearly 200 markets"; Brazil not named on the page: UNVERIFIED until the sign-up page is opened) | Updates: yes (`msstore`). First submission: **no**, manual in Partner Center | **Expected yes, UNVERIFIED first-hand** (Microsoft-signed package; Microsoft documents "no SmartScreen warnings", says nothing explicit about SAC) | **No**: MSIX replaces `pulso-install` (install, uninstall, autostart) |
| (b) Certum Open Source certificate | No: **EUR 49** (cloud), about one year | **Yes** (individuals only; no country list published: UNVERIFIED for Brazil) | **Not officially.** Community tools do it with the TOTP seed stored as a CI secret | **Expected yes, UNVERIFIED first-hand** (public CA, RSA 3072) | Yes |
| (c) Azure Artifact Signing | No: about USD 9.99/month, paid Azure subscription | **No** (individuals: USA and Canada only) | Yes | Yes (Microsoft calls it "the preferred way") | Yes |
| (d) SignPath Foundation | **Yes** | Yes (no personal identification) | Yes, with a manual approval per release | **Expected yes, UNVERIFIED first-hand** (Microsoft's own page lists it as "OV-level") | Yes |

Main new facts compared with the plan:

1. The Store route is now free for individuals and is the only free route that does **not**
   depend on project reputation. It was "about USD 19" when the plan was drafted from memory.
2. SignPath's form has a **required "Reputation" field**, and the two 2026 first-hand reports
   found were both asked for third-party references; one single-maintainer project was
   **declined** after about six weeks. For a new repository this is the most likely outcome of a
   first application. Risk 1 should be read as likelihood **high**, not medium.
3. Certum costs EUR 49 (not 69) for the cloud product, but unattended signing is unofficial.
4. Microsoft's SAC support page now says SAC can be re-enabled without a clean install, with a
   caveat about optional diagnostic data (owner decision only; see "Side note" at the end).
5. SignPath's pipeline policy (`github-build-policies` / `github-scm-policies`) has no mandated
   repository path: it is pasted in the SignPath UI or kept as an external definition in a repo.

---

## (a) Microsoft Store / MSIX

**Question:** can an individual in Brazil publish, for free, a per-user MSIX that contains a
full-trust Win32 tray app with a startup task, signed by Microsoft, and does it run under SAC?

| Point | Answer | Source |
|---|---|---|
| Individual account fee | **Free.** "The $19 registration fee is waived in the new flow." Company accounts are free too. Only via `https://storedeveloper.microsoft.com`; other entry points "will show the legacy flow" (which may still charge). | [1] [2] |
| Brazil | "available in nearly 200 markets worldwide". Brazil is **not named**: UNVERIFIED until the owner opens the sign-up page. | [1] |
| Identity | Personal Microsoft account (Entra work accounts are company-only) + **government-issued ID and a selfie**. No card. | [1] [2] |
| Who may use an individual account | Hobby / personal / non-commercial projects: fits Pulso. Cannot be converted to a company account later. | [2] |
| Signing | "The Microsoft Store will automatically re-sign your MSIX/AppX packages with a Microsoft certificate ... after your app passes certification." No certificate, token or HSM needed. | [3] [4] [5] |
| EXE/MSI in the Store | Not re-signed by the Store; the publisher must sign with a public CA. **Useless for us** (the single exe cannot go to the Store unsigned). | [3] [5] |
| SmartScreen | "No warnings" for Store MSIX. | [5] |
| SAC | Not stated explicitly anywhere. SAC rule: allowed if the cloud service predicts safe, else if "signed with a certificate issued by a certificate authority (CA) within the Trusted Root Program". A Store package is signed by Microsoft, so it should pass: **expected yes, UNVERIFIED first-hand.** | [6] [7] |
| Full-trust tray app | Allowed. The package declares the restricted capability `runFullTrust`; a medium-IL packaged app "needs to declare" it. At submission Partner Center detects it and asks for a justification on the "Submission options" page; "this may add some additional time". Usually not repeated for updates. | [8] |
| Startup task | `desktop:StartupTask` (`windows.startupTask`), Windows 10 1607+. For a packaged desktop app `Enabled="true"` enables it "when the app is first launched", without a consent prompt. Enabling at install time needs a custom capability we would not get. The user can turn it off in Settings/Task Manager; the app must read the state instead of writing the `Run` key. | [9] |
| Downloading adb at runtime | Policy 10.2.2 forbids changing the described functionality through dynamically included code; 10.2.3 forbids offering "secondary software that is not developed by you and does not enhance the functionality of your product". adb is required for the described function and is disclosed, so it should comply: **reviewer judgement, UNVERIFIED**. Say it in the listing and in "Notes for certification". | [10] (policies v7.20) |
| Review time | "up to three business days", restricted-capability review may add time. | [4] [8] |
| Packaging in GitHub Actions | `MakeAppx.exe` ships in the Windows SDK; the `windows-2025` runner image lists "Windows Software Development Kit 10.1.26100.9457" (image 20261129.346.1). The package for Store upload does not need a trusted signature. Manifest `Identity Name/Publisher` must be copied from Partner Center ("View app identity details"). | [3] [11] |
| Submission automation | `msstore` CLI (latest tag v0.4.4) and `microsoft/setup-msstore-cli` (latest tag v1.4, `cc9910a8d59f2eb55cbb83df0a3800cf3b5300e0`), both read with `git ls-remote --tags` today. Both are lightweight tags, so the SHA is the commit itself (no `^{}` entry for v0.4.4 or v1.4, checked 2026-12-07; only the moving `v1` tag of the action is annotated). Limits: "You must complete your app's first publication ... through Partner Center"; sign-in needs **Microsoft Entra ID** credentials ("don't use your MSA"), so the individual account must have an Entra tenant associated in Partner Center. Whether that association is offered to free individual accounts is **UNVERIFIED**. Free products only (fine). | [12] |
| Cost | USD 0. | [1] [5] |

Consequences for Pulso (design, not verified by any build):

- MSIX is a **second packaging**, not a signature for the existing exe. `pulso-install` (self-copy,
  shortcut, uninstall key, `Run` value, `--uninstall`) is replaced by the manifest: install and
  uninstall are done by Windows, autostart by the startup task. The plan already isolates this
  behind one interface.
- The GitHub release exe stays unsigned; only Store installs are Microsoft-signed. Updates come
  through the Store.
- Files written under `%LOCALAPPDATA%`/`%APPDATA%` by a packaged app are redirected to a
  per-package location (from memory, **UNVERIFIED**); the adb download path and the "nothing left
  after uninstall" tests must be re-proven for the packaged build.
- The Store account is a **personal identity** (the owner's Microsoft account, ID and selfie).
  It cannot be the `pulso-stack` GitHub identity. What is shown publicly is the publisher display
  name chosen in Partner Center; whether the legal name is also shown for individual accounts is
  **UNVERIFIED**. This is an owner decision, not a technical one.
- Partner Center asks for a privacy policy URL and age rating for the listing (from memory,
  **UNVERIFIED**); `CODE_SIGNING.md` (Privacy section) has the privacy text.

Steps if chosen: (1) owner registers at storedeveloper.microsoft.com and reserves the name
"Pulso"; (2) a spike adds `packaging/msix/AppxManifest.xml` + a CI job that runs `MakeAppx pack`
and uploads the `.msix` as an artifact; (3) owner uploads it in Partner Center with the
`runFullTrust` justification and the adb note; (4) after certification, install from the Store on
the SAC PC: this is the first-hand SAC proof; (5) only then automate updates with `msstore`.

Verdict: **yes, free, plausible; SAC and Brazil availability unproven until step 1 and step 4.**

## (b) Certum Open Source Code Signing

| Point | Answer | Source |
|---|---|---|
| Price | "Open Source Code Signing in the Cloud": **EUR 49.00** (shop page, price field 49). The variants on a physical card: code only EUR 25 (needs an existing cryptoCertum card and reader), set with card EUR 69. VAT for Brazil not checked. | [13] [14] |
| Validity | Not stated on the product page (**UNVERIFIED**; one year assumed). Industry maximum for code-signing certificates is now about 459 days (search result, not opened). | [13] |
| Who | Individuals only: "natural person data prefixed with 'Open Source Developer'". CN contains "Open Source Developer" + the **legal name**; O = "Open Source Developer". | [13] [15] |
| Verification | Identity document (ID card, passport, driving licence or residence card; automatic verification or photos holding the ID), a **utility bill** in the subscriber's name, and proof of the open-source project that must "indicate clearly the subscriber's relationship with the project". No country list published: Brazil **UNVERIFIED**. | [15] |
| Consequence of the proof rule | The owner's legal name would have to be visibly linked to the `pulso-stack` repository and appears in the signature of every download. Conflicts with the project rule of not using the personal identity. | [15] |
| Key storage | Cloud HSM (SimplySign, "FIPS 140-2 level 3 or CC EAL 4+"); the SimplySign mobile app generates access codes; SimplySign Desktop exposes a virtual smart card to `signtool`. RSA 3072 minimum. Up to 5,000 signatures a month. | [13] |
| Unattended CI | **No official support.** Community tools exist: the Rust crate `ssign` (takes the account e-mail and the **TOTP seed** from environment variables; its own docs warn the seed lets anyone sign as you until the QR code is re-issued) and a "Windows App Signing Setup Action" that installs SimplySign Desktop on the runner. Neither is from Certum; both mean a long-lived signing secret in GitHub and (second one) an extra downloaded binary in the release job. Whether Certum's terms allow extracting the seed is **UNVERIFIED**. Otherwise signing is interactive: the owner signs each release on a PC, which under SAC also means running the unsigned build tools nowhere, only `signtool` on an already built exe. | search results for [16] |
| Restriction | Certum "may revoke the certificate if it is used to sign commercially distributed software". Fine for Pulso. | [15] |
| SAC | Certum is a public CA and Certum states the certificate is "trusted by Microsoft"; by the SAC rule in [6] a valid signature should be accepted. No first-hand report found: **expected yes, UNVERIFIED**. SmartScreen reputation still starts at zero. | [6] [13] |

Verdict: **works on paper for EUR 49/year, but it is not free, puts the owner's legal name on
every binary, and has no supported unattended signing.** Stopgap only.

## (c) Azure Artifact Signing (formerly Trusted Signing)

- Eligibility today: "Public Trust certificates are available to organizations in the United
  States, Canada, the European Union, the United Kingdom, Australia, New Zealand, Japan, South
  Korea, Singapore, Switzerland, Norway, and Israel. **Individual developers must be located in the
  United States or Canada.**" (quickstart, updated 2026-11-20) [17]. Brazil is in neither list;
  "Brazil South" is only an Azure region for the resource, not an eligibility market.
  Microsoft's own "Code signing options" page [5] gives a shorter list for organizations ("USA,
  Canada, the European Union, and the United Kingdom"); the two Microsoft pages disagree there,
  but both say individuals are limited to the USA and Canada, which is all that matters here.
- Needs a paid Azure subscription (no free/trial/sponsored) [18]; about USD 9.99/month [5].
- Microsoft's SAC page calls it "the preferred way to sign your app" [7].

Verdict: **no** for an individual in Brazil. Re-check the quickstart note when Q4 is decided; the
list has grown during 2026.

## (d) SignPath Foundation

Conditions page (`https://signpath.org/terms`, still headed "Draft", read in full today) [19].
The ones that matter for Pulso:

- "Released: The project must already be released in the form that should be signed." No
  definition of "released"; **whether a GitHub pre-release counts is unknown** (question in the
  email).
- "No proprietary code: The project may not contain any proprietary, non open-source component
  ... However, you may include System Libraries in signed packages." adb is downloaded at run time
  and never shipped: **unknown** how they read it (question in the email).
- "Sign your own binaries only": only our exe is signed; Google's adb is never submitted.
- "Software that includes instructions or automated facilities for installation must also include
  ... uninstallation." Covered by `pulso.exe --uninstall`.
- "All team members must use multi-factor authentication for both SignPath and source code
  repository access".
- Roles Authors / Reviewers / Approvers. Nothing says they must be different people; one
  2026 applicant used "single-maintainer project" wording [21] (he was declined for reputation,
  not for that). **One-person acceptability: unknown** (question in the email).
- Code signing policy on the home page and the download/release pages, containing exactly:
  "Free code signing provided by SignPath.io, certificate by SignPath Foundation" (links to
  `https://about.signpath.io` and `https://signpath.org`), the roles, and a privacy policy link or
  the sentence "This program will not transfer any information to other networked systems unless
  specifically requested by the user or the person installing or operating it".
- Artifact configuration: product name = project name, same product version on all files.
- "Every release needs manual approval for signing." "We're under no obligation to accept your
  project"; "For executable programs ... we require a certain verifiable reputation."

Application form (`https://signpath.org/apply`, HubSpot form rendered in a browser today; `*` =
required): Project Name*, Repository URL*, Homepage URL*, Download URL ("This page must mention
that the project uses the SignPath Foundation for code signing"), Privacy Policy URL, Wikipedia
URL (optional), Tagline*, Category* (list), Description*, **Reputation*** ("links or information
showing that your project is widely used or trusted ... media coverage, blog posts, download
statistics, GitHub insights, or community discussions"), Maintainer Type (list), Build System*
(list), First Name*, Last Name*, Email*, Company Name, Primary Discovery Channel* (list), exact
source (optional), reCAPTCHA, checkbox "I have read and agree to the SignPath Foundation Code of
Conduct ..."*, marketing checkbox (optional), data-processing checkbox*. List options were not
opened. The owner fills and submits it himself (name, e-mail, CAPTCHA, consent).

| Point | Answer | Source |
|---|---|---|
| Cost | Free. | [20] |
| Identity | "No need for personal identification"; the certificate is issued to SignPath Foundation, which appears as publisher. | [19] [20] |
| Typical time | No official figure. First-hand 2026: (1) applied mid-February, receipt after about 10 days, references requested a week later, **declined about six weeks after applying**, single maintainer, "Having many stars alone is not enough"; (2) Denemo: applied 19 March, references requested 25 March, still open 8 April. Plan for 4-8 weeks and a reputation question. | [21] [22] |
| Pre-release counts as "released"? | **Unknown.** Email question 3. | [19] |
| Policy file location in the repo | **No mandated path.** "In SignPath, create a Pipeline Policy with either an internal definition, i.e. YAML pasted in the web interface or an external definition stored in a source code repository. For each signing policy, one or more pipeline policies can be added." Level is Log (entry shown on the signing request) or Enforce (request denied). Path, file name and branch of an external definition are **not documented** on that page, and who sets the policy for Foundation projects (SignPath or the maintainer) is **unknown**: ask during onboarding, not in the pre-application email. | [23] [27] |
| CI | `signpath/github-action-submit-signing-request` v3.2 = `a2c5b60d9c75f073142b653c354b632eedce097b` (`git ls-remote --tags` today; `v3` points to the same commit). | [23] |
| SAC | Microsoft's "Code signing options" page (2026-10-29) has a section "Open source: SignPath Foundation" and says it "provides OV-level certificate signing". Combined with [6], a signed exe should run. **No first-hand SAC report for a SignPath-signed binary was found** in two searches: UNVERIFIED. Signed software is still blocked under SAC when the installer extracts **unsigned** files (WinFsp #527, Inno Setup temp file): this supports the single-PE decision. | [5] [24] |
| Contact | `support@signpath.io` ("Use for first interactions or single requests"); `info@signpath.io` is the company's general address. No Foundation-specific address is published. | [25] |

Verdict: **free and the right long-term publisher, but acceptance of a new one-person project
without third-party mentions is unlikely on the first try.**

---

## Recommendation for Q4 (consistent with the owner's defaults)

1. **Keep the default:** stay unsigned on Windows, buy nothing, keep v0 for SAC PCs. Apply to
   SignPath with `v0.1.0-beta.N` as planned and send the pre-question email now
   (`docs/signpath-pre-question-email.md`).
2. **Expect a reputation objection** and prepare for it instead of being surprised: collect
   third-party evidence during the beta (testers' issues, a forum or blog post by someone else,
   download counts). Re-applying later is explicitly invited.
3. **If SignPath declines or is silent at the Q4 date, the free fallback is the Microsoft Store
   (MSIX)**, not Certum. It costs no money and no reputation, but it costs (i) a second packaging
   path, (ii) the owner's personal Microsoft account with ID + selfie. It needs an explicit owner
   decision because of (ii). A two-step check costs nothing and can be done at any time: open
   `https://storedeveloper.microsoft.com` and confirm Brazil and "free" are offered, without
   registering.
4. **Do not buy Certum** unless the owner decides that his legal name as publisher is acceptable
   and that signing each release by hand (or keeping a TOTP seed in CI) is acceptable. EUR 49.
5. **Azure Artifact Signing:** not available; re-check the eligibility note at the Q4 date.

Q5 (roles): state "single maintainer: author, reviewer and approver are the same person" openly
in the policy page (Privacy section of `CODE_SIGNING.md`) and ask SignPath whether that is
acceptable (email question 1).

Proposed edits to the plan (for the lane that owns `RUST-PLAN-DRAFT.md`; this spike did not touch
it): risk 1 likelihood M -> H with the reason above; Q4 text "Certum about EUR 69" -> "EUR 49,
cloud"; "Microsoft Store" -> "free for individuals since 2025, needs personal ID"; row S4
acceptance satisfied by this file; section 6.4, the sentence that calls the location of the
`github-build-policies` / `github-scm-policies` file UNVERIFIED and "asked in the email" ->
"no mandated path: internal YAML in the SignPath UI or an external definition in a repo
(docs.signpath.io/pipeline-policies); who sets it for Foundation projects is asked at
onboarding"; the pre-question email now has four questions, not five.

## Side note: SAC can be switched back on

Microsoft's SAC support page now says: "Recent Windows updates allow Smart App Control to be
re-enabled without requiring a clean installation" [26] (the sentence is only on the support
page; the Learn overview [6] does not have it). The same page still says that when SAC is off
because optional diagnostic data was not sent, turning it on needs a reset or reinstall of
Windows with optional diagnostic data selected during setup, and then repeats that recent updates
allow enabling it from the Windows Security app; so the re-enable path may depend on the
diagnostic-data setting. Until now turning SAC off was one-way. This does not change the plan
(the owner's rule is that SAC stays on, and switching it off is his decision alone), but it
changes what "the owner cannot run his own app" costs. Not verified on build 26300.

## Not verified (complete list)

- Brazil is among the "nearly 200 markets" of the free individual Store account.
- A Store-installed MSIX full-trust app runs under SAC enforcement (no first-hand evidence).
- A SignPath-Foundation-signed or Certum-signed exe runs under SAC (rule says yes; no first-hand
  report found).
- Store reviewers accept the runtime adb download; `runFullTrust` justification outcome.
- `msstore` with a free individual account (Entra tenant association).
- Public display of the legal name for individual Store accounts; privacy-policy URL requirement.
- Packaged-app file redirection for the adb download path.
- Certum: validity period, Brazil acceptance, VAT, whether TOTP-seed automation is permitted.
- SignPath: pre-release = "released"; one-person team; self-installing exe; runtime download vs
  "no proprietary code"; who sets the pipeline policy for Foundation projects and, for an
  external definition, its path and branch; which CA issues the Foundation certificate.
- What the WebView2 runtime and `adb` transfer over the network on their own while Pulso runs
  (needed for the Privacy section of `CODE_SIGNING.md`; to be measured in CI).
- SAC re-enable without reinstall when optional diagnostic data is off (support page is
  ambiguous); not tried on build 26300.
- The form's drop-down options (Category, Maintainer Type, Build System, Discovery Channel).

## Sources (all opened 2026-12-07 unless marked "search result")

1. https://learn.microsoft.com/en-us/windows/apps/publish/whats-new-individual-developer
2. https://learn.microsoft.com/en-us/windows/apps/publish/partner-center/open-a-developer-account (2026-10-29)
3. https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-package-requirements
4. https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msix/app-certification-process
5. https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options (2026-10-29)
6. https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/overview (2026-09-30; the SAC rule quoted in parts a, b and d)
7. https://learn.microsoft.com/en-us/windows/apps/develop/smart-app-control/code-signing-for-smart-app-control (2026-09-25; "supports both RSA and elliptic curve cryptography (ECC)")
8. https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/app-capability-declarations (2026-12-02)
9. https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/uapmanifestschema/element-desktop-startuptask
10. https://learn.microsoft.com/en-us/windows/apps/publish/store-policies (version 7.20, 2026-09-14)
11. https://github.com/actions/runner-images/blob/main/images/windows/Windows2025-Readme.md
12. https://learn.microsoft.com/en-us/windows/apps/publish/msstore-dev-cli/overview ; tags of
    https://github.com/microsoft/msstore-cli and https://github.com/microsoft/setup-msstore-cli
13. https://shop.certum.eu/open-source-code-signing-on-simplysign.html
14. https://shop.certum.eu/open-source-code-signing-code.html ; https://shop.certum.eu/open-source-code-signing.html
15. https://support.certum.eu/en/code-signing-required-documents/
16. https://docs.rs/ssign ; "Windows App Signing Setup Action" (search results only, pages not opened)
17. https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart
18. https://learn.microsoft.com/en-us/azure/artifact-signing/faq (2026-11-17)
19. https://signpath.org/terms
20. https://signpath.org/ ; https://signpath.org/about ; https://signpath.org/apply
21. https://zenn.dev/shm_7ec/articles/signpath-oss-code-signing?locale=en (machine-translated)
22. https://www.mail-archive.com/denemo-devel@gnu.org/msg12066.html
23. https://docs.signpath.io/trusted-build-systems/github ; tags of
    https://github.com/signpath/github-action-submit-signing-request
24. https://github.com/winfsp/winfsp/issues/527 ; https://groups.google.com/g/innosetup/c/yQ0Hb5H3_Gs (search result)
25. https://about.signpath.io/support ; https://about.signpath.io/product/open-source
26. https://support.microsoft.com/en-us/topic/what-is-smart-app-control-285ea03d-fa88-4d56-882e-6698afdb7003 (the re-enable sentences; split from [6])
27. https://docs.signpath.io/pipeline-policies
