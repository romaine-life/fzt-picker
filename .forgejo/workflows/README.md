# No workflows here

fzt-picker's CI is pipeline-templates' `go`, `rust` and `release` suites, which Forgejo
runs from the repo's `ci-` topics. This folder stays so Forgejo reads it and finds nothing:
with no `.forgejo/workflows`, Forgejo runs `.github/workflows/` itself, so a GitHub
workflow added later would run on Forgejo too.
