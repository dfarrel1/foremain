# work-host: a cloud instance for agent sessions

The Terraform module of [design section 47](../../../../docs/design.md#47-work-hosts-and-runner-pools-as-code). A deployment vendors it from a foremAIn release into its own infrastructure repository, sets every value, and applies it with its own tooling. foremAIn never applies it.

What it builds, for one host:

| Part | Detail |
|---|---|
| Instance | The newest image matching `os_image` at first boot; a new image or an edited `user_data` never replaces the host (`ignore_changes`); replace on purpose with `terraform apply -replace`. A replacement destroys the root disk and what is on it, sign-ins and work included; the data volume stays and is attached to the new host |
| Network | A security group with egress only; inbound rules only from `ingress` |
| Metadata service | IMDSv2 required, hop limit 1 (fixed) |
| Disks | Encrypted gp3 root volume; an encrypted gp3 data volume when `data_volume_gb` is above 0 |
| Instance role | Session transport only (`AmazonSSMManagedInstanceCore`); parameter and secret reads always denied; `role_deny_actions` denied as well |
| Operator-only deny | A managed policy that denies sessions, commands, SSH keys, images, snapshots, attribute and instance profile changes, root volume replacement and volume detach on the instance and its volumes. It binds only `deny_attach_groups` and `deny_attach_roles`, and in them every principal but `operator_principal_arn`: name every group and role that could otherwise get in. Its resource ARNs take the region and account from the provider |
| Retirement | A plan after `retire_after` is refused |

The operator-only deny does not stop:

- a principal in none of the named groups and roles, or one that may change IAM and so detach the policy;
- `ssm:StartAutomationExecution` and maintenance window tasks, which name no instance for a policy to match;
- a tunnel through an EC2 Instance Connect endpoint (`ec2-instance-connect:OpenTunnel`), which is granted on the endpoint. It reaches the host only through a rule in `ingress`.

There is no idle stop: agent sessions run for days. Workers that should stop when idle use `templates/remote-workers/modules/dev-host`.

## Use

```hcl
module "work_host" {
  source = "./modules/work-host" # vendored from a foremAIn release

  name                   = "agents-1"
  role                   = "work-host"
  owner                  = "platform"
  description            = "Agent sessions"
  retire_after           = "2027-06-30"
  instance_type          = "c8i.4xlarge"
  architecture           = "x86_64"
  os_image               = { owners = ["099720109477"], name = "ubuntu/images/hvm-ssd-gp3/ubuntu-noble-24.04-amd64-server-*" }
  root_volume_gb         = 300
  az                     = "eu-west-3a"
  operator_principal_arn = "arn:aws:iam::111122223333:user/operator"
  deny_attach_groups     = ["administrators"]
  deny_attach_roles      = []
  role_deny_actions      = ["bedrock:*", "bedrock-runtime:*"]
}
```

Outputs: `instance_id`, `instance_arn`, `role_name`, `root_volume_id`, `data_volume_id`, `operator_only_policy_arn`, and `session_command`, `start_command`, `stop_command`, each starting with `cli_prefix`.

## Test

```bash
terraform init -backend=false
terraform test
```

The tests run on a mocked AWS provider: no account and no credentials. `.terraform.lock.hcl` pins the provider the tests run with, by checksum; a deployment keeps its own lock file at its root.
