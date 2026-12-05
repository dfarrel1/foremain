# Remote host templates (AWS example)

Example Terraform for three kinds of temporary EC2 host. foremAIn never runs these: creating and deleting machines belongs to the person's own infrastructure tooling (design 23.13). Copy the directory into your own infrastructure repository and set every value yourself.

Every host has no inbound port (sessions only through AWS Systems Manager), IMDSv2 only, an encrypted `gp3` root volume, an instance role limited to `AmazonSSMManagedInstanceCore` (the `identity: transport-only` case of design 23.2), and an on-host idle stop (`modules/dev-host/files/idle-stop.sh.tftpl`): a timer that powers the host off after a set number of minutes with no SSH or SSM session, no process matching the host's busy pattern, no GPU above 10 percent and no hold file (`/etc/dev-host-hold`). It needs no credential and no CloudWatch alarm. A new Canonical image or an edited first-boot file never replaces a host (`ignore_changes`); replace one on purpose with `terraform apply -replace=<address>`. Every host is off until its `*_enabled` variable is `true`, and an enabled host refuses to plan until its `*_retire_after` date is set.

| Template | Host | Default instance | Use | Idle stop |
|---|---|---|---|---|
| `cloud-worker.tf` | Build and test runner with nested KVM (`/dev/kvm`) | `m8i.8xlarge` | A design-23 worker: VM test suites, parallel builds | 180 min |
| `gpu-worker.tf` | Single-GPU model server: Ollama on `127.0.0.1:11434` | `g6e.2xlarge` (1x L40S, 48 GB) | An open-weights model reached over an SSM port forward | 120 min |
| `frontier-gpu-worker.tf` | Multi-GPU model server: vLLM on `127.0.0.1:8000` | `p5e.48xlarge` (8x H200, 1128 GB) | Short measurements of a large mixture-of-experts model | 60 min, plus a power-off timer 175 minutes after each boot |

The two GPU hosts are model servers, not design-23 workers: they listen on a loopback port, which the designed, not built, `foremain worker check` would report as a difference. Run jobs on `cloud-worker`; reach the model servers only through a port forward.

A stopped instance still bills its root volume. Destroy a host (set `*_enabled = false` and apply) when the work is done.

## Use

```bash
cp -r templates/remote-workers/ <your-infra-repo>/workers/
cd <your-infra-repo>/workers
cp backend.hcl.example backend.hcl   # state bucket, key, region; keep it out of git
# terraform.tfvars: aws_account_id, aws_region, az, and for each host you enable,
# *_enabled = true and *_retire_after = "YYYY-MM-DD"
terraform init -backend-config=backend.hcl
terraform plan
```

State is remote from the first apply (partial S3 backend, S3-native locking, Terraform 1.10 or later). `aws_account_id` is a fuse: the provider refuses credentials for any other account. The module's `description` and `owner` become tags on an IAM role, so they accept letters, digits, spaces and `_ . : / = + - @` only.

## Reaching a model server

```bash
aws ssm start-session \
  --region <region> \
  --target <instance-id> \
  --document-name AWS-StartPortForwardingSession \
  --parameters '{"portNumber":["11434"],"localPortNumber":["11434"]}'
```

`terraform output gpu_worker_tunnel_command` prints this command for the running host. Then point `foremain lens --guide --ollama-addr 127.0.0.1:11434` or a local-model harness at the forwarded port.

## Instance quotas

The GPU user data installs the driver with `ubuntu-drivers install --gpgpu` and then `nvidia-utils-<branch>-server` for that driver, so `nvidia-smi` is there for the `gpu-worker-check` GPU row and the idle stop's GPU test; on a GPU host without it, the idle stop logs that it cannot see GPU use. Ollama (0.40.19) and vLLM (0.34.0) are pinned in the user data; bump them deliberately. p5e and p5en instances are offered in fewer regions than p5; check your region.

New AWS accounts often have a quota of 0 vCPUs for G and VT instances (quota code `L-DB2E81BA`) and for P instances (`L-417A185B`). Check the quota in your region before enabling a GPU host. A managed model service that bills per token is the alternative when an hourly GPU host does not pay for itself.
