# PR triage event policy

`Label PRs` uses `pull_request_target` to label fork PRs without checking out
contributor code. The upstream schema-version workflow is not part of this fork.

GitHub stores the active policy in repository settings. If this policy is needed,
a repository administrator can apply it once from the repository root.

```sh
gh api --method POST repos/PowerDi/cc-switch-remote/actions/policies \
  --input .github/policies/pr-triage.json
```

On the next newly opened fork PR, check that `Label PRs` applies the matching labels.
