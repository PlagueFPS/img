# Release the CLI

Merging the release PR publishes. When the `package.json` version changes on `main`,
**Rust Release** (`.github/workflows/rust-release.yml`) runs CI, builds every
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

A package must exist before it can have a trusted publisher. When adding a platform,
first publish a placeholder from your own account. You need npm 11.15.0 or later,
2FA enabled, and `npm login`. For example:

```sh
pkg=@plaguefps/img-linux-x64-gnu
dir="$(mktemp -d)"
cat > "$dir/package.json" <<JSON
{
  "name": "$pkg",
  "version": "0.0.0-stage",
  "description": "Placeholder for a native @plaguefps/img binary.",
  "license": "MIT",
  "repository": { "type": "git", "url": "git+https://github.com/PlagueFPS/img.git" }
}
JSON
npm publish "$dir" --access public --tag stage
npm trust github "$pkg" --file rust-release.yml --repo PlagueFPS/img --allow-publish
```

npm expires a new trusted publisher that has no successful publish within 2 days,
so do this shortly before a release. If the workflow file is renamed, replace the
trusted publisher on every package. Use `npm trust list <package>` and
`npm trust revoke <package> --id=<id>` to remove an old one.

## Recover from an interrupted release

Use **Re-run failed jobs** on the failed run, which stays on the same commit. It
skips packages npm already accepted and creates or updates the GitHub Release.

npm versions cannot be overwritten. If a fix needs a new commit after npm accepted
any package, release a new patch version instead of publishing the rest of the old
version from different code.
