# Release the CLI

Merging the release PR publishes. When the `package.json` version changes on `main`,
**Rust Release** (`.github/workflows/publish.yml`) runs CI, builds every
platform, publishes the npm packages, and creates the GitHub Release and its tag.
Other merges to `main` only update the draft release PR.

A release contains all code at that commit, including changes with no changeset.
Changesets describe releases. They do not select which code gets published.

## Record a change

Run `pnpm changeset` in a feature or fix branch. Commit the generated file under
`.changeset/` with the code. Write the summary for someone using the CLI.

Use patch for compatible fixes and minor for new features. Before 1.0, use minor
for breaking changes and include migration instructions. After 1.0, use major for
breaking changes. For changes with no user-facing effect, run
`pnpm changeset add --empty`.

## Publish a version

1. Let normal PRs accumulate on `main`. **Prepare release** maintains a draft PR
   titled `chore(release): version package`. It updates `package.json`, the
   changelog, `Cargo.toml`, and `Cargo.lock` together.
2. Review the version and release notes, and wait for CI to pass. If CI is waiting
   for approval on the bot's PR, approve it or run **CI** manually on that branch.
3. Mark the PR ready and merge it. Keep auto-merge disabled on release PRs.
4. Confirm **Rust Release** succeeded and that npm and GitHub Releases both show
   the new version.

Pull requests that touch native code also run **Release builds**, which builds and
tests every released platform without publishing.

**Release builds** also runs when native code merges to `main`, to fill the Cargo caches
that releases restore. A release never saves caches, so one that starts before that run
finishes, or after a new Rust version, compiles every dependency and takes longer.

Codec tests run beside the builds with the `release-test` profile, which is `release`
without ThinLTO. The published binary still uses ThinLTO and gets a smoke test.

The Apple Silicon binary is cross-compiled on an Intel Mac runner, because GitHub's
arm64 macOS runners are sometimes unavailable. The release only checks that binary's
architecture, signature, and minimum macOS version. It runs for real in the
**Test (aarch64-apple-darwin)** job on pull requests, so check that job on the
release PR before merging. If it was cancelled for lack of a runner, re-run it.

To publish a version that is already on `main` but was never released, open
**Actions > Rust Release > Run workflow** and select `main`. The optional version
input must match `package.json`. Pending non-empty changesets block publication.

## Set up npm publishing

Publishing uses [npm trusted publishing](https://docs.npmjs.com/trusted-publishers/),
so there is no `NPM_TOKEN` secret. Every package needs its own trusted publisher:

- `@plaguefps/img`
- `@plaguefps/img-linux-x64-gnu`
- `@plaguefps/img-linux-arm64-gnu`
- `@plaguefps/img-darwin-arm64`
- `@plaguefps/img-darwin-x64`
- `@plaguefps/img-win32-x64-msvc`

When adding a platform, set up its trusted publisher before the first release that
includes it. You need npm 11.15.0 or later, 2FA enabled, and `npm login`:

```sh
npm trust github @plaguefps/img-linux-x64-gnu --file publish.yml --repo plagueoss/img --allow-publish
```

npm expires a new trusted publisher that has no successful publish within 2 days,
so do this shortly before a release. If the workflow file is renamed or the repository
moves to another owner or name, replace the trusted publisher on every package. The
`repository` URL in `package.json` and `scripts/stage-npm-packages.mjs` must also match
the GitHub repository exactly, including case. Use `npm trust list <package>` and
`npm trust revoke <package> --id=<id>` to remove an old one.

## Set up GitHub

**Prepare release** opens the release PR with the workflow's own token. Enable
**Allow GitHub Actions to create and approve pull requests** under
**Settings > Actions > General**, first for the organization and then for the
repository. Otherwise it cannot create the PR.

## Recover from an interrupted release

Use **Re-run failed jobs** on the failed run, which stays on the same commit. It
skips packages npm already accepted and creates or updates the GitHub Release.

npm versions cannot be overwritten. If a fix needs a new commit after npm accepted
any package, release a new patch version instead of publishing the rest of the old
version from different code.
