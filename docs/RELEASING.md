# Release process

The maintainer prepares releases; pull requests are not accepted. Releases use reviewed version tags and a manually dispatched draft workflow. Repository visibility changes and final publication are separate, explicitly authorized operations.

Routine Windows CI checks development builds. Run **Windows package verification** on the candidate revision before preparing a release. This workflow builds and tests a release package and retains its ZIP and checksum for two days. It also runs automatically for changes to dependencies, build and packaging scripts, workflows, assets and licence files. The tagged draft workflow below independently builds and verifies the release source.

## Candidate checks

1. Update CHANGELOG.md and choose the release version. The reviewed Git tag supplies the app version for the draft build. Preserve the observation schema and contract identifiers unless the observation format changes deliberately.
2. Use a clean checkout with the pinned Rust toolchain. Run Install-QualityTools.ps1, Test-Dependencies.ps1 and Test-PublicContent.ps1.
3. Run Build.ps1 into a new output folder. This checks formatting, Clippy with warnings denied, all first-party tests and vendor hashes before the release build.
4. Run Package-Release.ps1 and Test-Release.ps1. Verify the executable, eight native stage renders (including both FADEOUT display substages and unknown timing), native icon extraction/loading/window assignment, dialog defaults/Save/Cancel/error handling, licence inventory, extraction guards and install/upgrade/rollback regressions.
5. When a change affects the game's integration with the overlay or changes the supported game version, run the candidate's bounded `--self-test-reader ABSOLUTE-PRIVATE-DIRECTORY` diagnostic against the supported running game. Verify the affected game features. Run the relevant app checks for changes limited to desktop behavior. Those changes do not require a loaded game world. Record the supported game build, live checks, untested conditions and CI links in the internal release acceptance record. Keep captures and caches private.
6. Review public content and all Git history again, including any newly added binary assets. Review the documented maintenance exception in deny.toml. Keep unsigned distribution and its SmartScreen guidance explicit. Verify offline first-run extraction, Rust licence notices, an empty asset cache, cache reuse and setup cancellation before publication.

The build uses locked dependencies, static Visual C++ runtime linkage, thin LTO, one code-generation unit and stripped symbols. It remaps source and cache paths. ZIP entry ordering and timestamps are stable; compiler output can vary across SDK and toolchain environments.

## Public-repository checks

Review the current tracked files and every reachable branch and tag before making the repository public. Keep account paths, credentials, settings, captures, saves, extracted game assets and raw verification output in ignored local storage. Check Git author/committer email addresses as well as file contents. Preserve history; any necessary history rewrite needs separate review and authorization.

Check the retained-source inventory, licence declarations, notice export, bundled font hashes and artwork permission. Keep source and asset provenance in [PROVENANCE.md](PROVENANCE.md). The app ZIP contains the executable, its player README, licence notices and dependency/file inventories; maintenance guides and local audit reports do not belong in it.

The public README must describe the download that actually exists. Check the final committed source through both Windows CI and Windows package verification, and retain their results with the release-specific live checks in the internal acceptance record. Keep test logs and acceptance notes out of public documentation and release notes.

Check main-branch protection and private vulnerability reporting through the authenticated repository settings. Protect against unintended force pushes and deletion; select any required status checks to fit the owner's maintenance workflow. Do not require external pull requests as a release prerequisite. Protection availability depends on the repository plan and visibility; see [GitHub protected branches](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-protected-branches).

GitHub private vulnerability reporting is available for public repositories; see [GitHub's configuration guide](https://docs.github.com/en/code-security/how-tos/report-and-fix-vulnerabilities/configure-vulnerability-reporting/configure-for-a-repository). Where the current plan prevents protection of a private repository, apply and verify protection and private reporting immediately after an explicitly authorized visibility change, before announcing the repository or publishing an app download. Until private reporting is enabled, SECURITY.md describes the fallback contact process. Repository visibility and settings changes remain separate authorized actions.

## Draft preparation

After reviewing and committing the candidate, create an annotated version tag on that reviewed commit and push it. Tags must exist before dispatch.

| Release channel | Dispatch branch | Tag format |
| --- | --- | --- |
| Stable | main | vMAJOR.MINOR.PATCH |
| Beta | main | vMAJOR.MINOR.PATCH-beta.N |
| Update 3 preview | update3 | vMAJOR.MINOR.PATCH-update3.N |

Manually dispatch **Prepare draft release** from the appropriate branch with the existing tag and the release checks confirmation. The workflow rejects missing tags, tags outside that branch's history and packages whose app version differs from the selected tag. It builds and tests the tagged source and creates an **unpublished draft**. The workflow marks beta and Update 3 drafts as **Pre-release**. After publication, the latest stable release stays in place and automatic update checks continue to use it. The branch and tag rules are covered by the offline Test-ReleasePolicy.ps1 check.

If the asset upload is interrupted, rerun the draft job for the same tag. It resumes the matching unpublished draft, preserves its notes, and checks the SHA-256 digest of each attached file. The ordinary CI workflow has read-only repository permissions. Only the final draft job gets contents:write.

Review the downloaded archive, checksums, release notes and supported public game version. Public release notes describe the features, improvements and fixes included in the release. Keep verification results, CI links, test counts, commit provenance and preparation instructions in the internal acceptance record. Put material user-facing requirements and known product limitations in the compatibility or support documentation. Publishing the draft requires explicit owner approval; draft preparation never publishes it.

Publishing a GitHub release runs **Sync bug report versions** to update the bug form on main from published release tags. To refresh the list manually, dispatch that workflow from main.

## Workflow security

GitHub recommends full commit pins for third-party actions; the checkout/upload/download steps use reviewed official action SHAs. See [GitHub secure-use guidance](https://docs.github.com/en/actions/reference/security/secure-use). Inputs are passed through environment variables and version-validated before shell use. PR checks use read-only repository permissions.

GitHub's draft flag is an explicit unpublished state; see the [release API](https://docs.github.com/en/rest/releases/releases#create-a-release). Candidate executables are unsigned.

## Microsoft Store updates

For a stable tag that includes Store packaging, **Prepare draft release** produces both outputs from one build. The GitHub draft gets the portable ZIP and its checksum. In the same Actions run, download **microsoft-store-msix** for the unsigned x64 MSIX and its checksum. Upload the MSIX to the existing [StarRupture Overlay](https://apps.microsoft.com/detail/9NH3C15FBCF4) listing in Partner Center. Draft preparation requires no Store credentials. Beta and Update 3 previews produce the GitHub ZIP only.

To rebuild just the Store package, run **Microsoft Store update** manually from `main` with a stable tag that includes Store packaging. This run produces the MSIX artifact for manual upload. To submit automatically when a stable GitHub release is published, configure the optional authorisation below.

### Optional automatic submission

1. Sign in to Partner Center with the account that owns the listing. In **Account settings → Tenants**, choose **Create Microsoft Entra ID** or associate an existing tenant. If your Individual account does not show the tenant or application-management controls, or the tenant flow redirects to a business sign-up page, ask [Microsoft Store developer support](https://learn.microsoft.com/en-us/windows/apps/publish/partner-center/support) about connecting a tenant to the existing account. Use the MSIX from draft preparation and upload it through Partner Center while API access is unavailable. [Microsoft tenant creation instructions](https://learn.microsoft.com/en-us/windows/apps/publish/partner-center/create-new-azure-ad-tenant)
2. In the Entra admin center, open **App registrations → New registration** and create an application dedicated to Store updates. Use the single-tenant option. Copy the Directory (tenant) ID and Application (client) ID. Under **Certificates & secrets**, create a client secret and copy its **Value**. In Partner Center, go to **Account settings → User management → Microsoft Entra applications**, add this application, and assign **Manager**. Copy the Seller ID from **Account settings → Identifiers** or **Developer settings**. [Microsoft authentication instructions](https://learn.microsoft.com/en-us/windows/apps/publish/msstore-dev-cli/github-actions#prerequisite)
3. In GitHub, open **Settings → Environments** and create `microsoft-store`. Add these environment secrets. Keep the client secret value in GitHub and rotate it before expiry.

   | Environment secret | Value |
   | --- | --- |
   | `AZURE_AD_TENANT_ID` | Entra Directory (tenant) ID |
   | `AZURE_AD_APPLICATION_CLIENT_ID` | Entra Application (client) ID |
   | `AZURE_AD_APPLICATION_SECRET` | Client secret **Value** |
   | `SELLER_ID` | Partner Center Seller ID |

4. Once the first Store version is live, set the repository Actions variable `MS_STORE_PUBLISH_ENABLED` to `true`. Publishing the next stable GitHub release triggers the Store workflow. Drafts and prereleases skip submission. Use Partner Center to follow certification and publication.

The submission job checks the live Store identity and version and stops if there is already a pending submission. Microsoft’s CLI can replace a pending draft when publishing, so finish or resolve any manual draft before releasing through GitHub. If a submit step fails after reaching Microsoft, inspect Partner Center before rerunning the failed job. [Microsoft CLI behaviour](https://learn.microsoft.com/en-us/windows/apps/publish/msstore-dev-cli/commands#publish-command)
