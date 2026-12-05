# The end-to-end harness

`make e2e` runs the end-to-end harness in CI; one run takes about 40 minutes. Each service reads
its settings from `config/<service>.yaml`, where `${NAME}` is filled from the environment at
start-up; a service whose variable is not set stops with `<NAME> is not set`. The CI job's
environment is `ci/e2e-env.yaml`. `ci/history.md` lists the job's recent runs.
