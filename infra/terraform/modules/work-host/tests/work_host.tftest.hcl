# terraform test with a mocked provider: no cloud account, no credentials.

mock_provider "aws" {
  mock_data "aws_region" {
    defaults = { region = "eu-west-3" }
  }
  mock_data "aws_caller_identity" {
    defaults = { account_id = "000000000000" }
  }
  mock_data "aws_partition" {
    defaults = { partition = "aws" }
  }
  mock_data "aws_ami" {
    defaults = { id = "ami-00000000000000000" }
  }
  mock_data "aws_vpc" {
    defaults = { id = "vpc-00000000" }
  }
  mock_data "aws_subnets" {
    defaults = { ids = ["subnet-00000000"] }
  }
  mock_data "aws_subnet" {
    defaults = { vpc_id = "vpc-11111111", availability_zone = "eu-west-3c" }
  }
  mock_resource "aws_instance" {
    defaults = {
      id                = "i-00000000000000000"
      arn               = "arn:aws:ec2:eu-west-3:000000000000:instance/i-00000000000000000"
      availability_zone = "eu-west-3b" # not az: the data volume must not follow it
      root_block_device = { volume_id = "vol-00000000000000001" }
    }
  }
  mock_resource "aws_ebs_volume" {
    defaults = { id = "vol-00000000000000002" }
  }
  mock_resource "aws_iam_policy" {
    defaults = { arn = "arn:aws:iam::000000000000:policy/example-operator-only" }
  }
}

variables {
  name                   = "example-host"
  role                   = "work-host"
  owner                  = "example-team"
  description            = "Example work host"
  retire_after           = "2999-12-31"
  instance_type          = "m8i.large"
  architecture           = "x86_64"
  os_image               = { owners = ["000000000000"], name = "example-image-*" }
  root_volume_gb         = 100
  az                     = "eu-west-3a"
  operator_principal_arn = "arn:aws:iam::000000000000:user/operator"
  deny_attach_groups     = ["admins"]
  deny_attach_roles      = []
}

run "defaults_have_no_inbound_rule_and_require_imdsv2" {
  command = apply

  assert {
    condition     = length(aws_vpc_security_group_ingress_rule.this) == 0
    error_message = "no inbound rule by default"
  }
  assert {
    condition     = aws_instance.this.metadata_options[0].http_tokens == "required"
    error_message = "IMDSv2 must be required"
  }
  assert {
    condition     = aws_instance.this.root_block_device[0].encrypted
    error_message = "root volume must be encrypted"
  }
  assert {
    condition     = length(aws_ebs_volume.data) == 0 && output.data_volume_id == null
    error_message = "no data volume by default"
  }
}

run "role_always_denies_parameter_and_secret_reads" {
  command = apply

  assert {
    condition     = contains(jsondecode(aws_iam_role_policy.deny.policy).Statement[0].Action, "secretsmanager:GetSecretValue")
    error_message = "secret reads must be denied"
  }
  assert {
    condition     = length(jsondecode(aws_iam_role_policy.deny.policy).Statement) == 1
    error_message = "no deployment statement when role_deny_actions is empty"
  }
}

run "deployment_denies_are_added" {
  command = apply
  variables {
    role_deny_actions = ["bedrock:*"]
  }
  assert {
    condition     = jsondecode(aws_iam_role_policy.deny.policy).Statement[1].Action == ["bedrock:*"]
    error_message = "role_deny_actions must reach the role policy"
  }
}

run "operator_deny_covers_instance_and_volumes_from_provider_region_and_account" {
  command = apply
  variables {
    data_volume_gb    = 200
    deny_attach_roles = ["deployer"]
  }
  assert {
    condition = jsondecode(aws_iam_policy.operator_only.policy).Statement[0].Resource == [
      "arn:aws:ec2:eu-west-3:000000000000:instance/i-00000000000000000",
      "arn:aws:ec2:eu-west-3:000000000000:volume/vol-00000000000000001",
      "arn:aws:ec2:eu-west-3:000000000000:volume/vol-00000000000000002",
    ]
    error_message = "deny resources: instance, root volume, data volume"
  }
  assert {
    condition     = jsondecode(aws_iam_policy.operator_only.policy).Statement[0].Condition.ArnNotEquals["aws:PrincipalArn"] == var.operator_principal_arn
    error_message = "the deny must admit only the operator"
  }
  assert {
    condition     = length(aws_iam_group_policy_attachment.operator_only) == 1 && length(aws_iam_role_policy_attachment.operator_only) == 1
    error_message = "the deny is attached to each named group and role"
  }
}

run "operator_deny_covers_every_way_to_change_the_hosts_role_or_root_disk" {
  command = apply
  assert {
    condition = length(setsubtract([
      "ssm:UpdateAssociation",
      "ec2:AssociateIamInstanceProfile",
      "ec2:ReplaceIamInstanceProfileAssociation",
      "ec2:CreateReplaceRootVolumeTask",
    ], jsondecode(aws_iam_policy.operator_only.policy).Statement[0].Action)) == 0
    error_message = "the deny must cover associations, instance profile changes and root volume replacement"
  }
}

run "given_subnet_is_used" {
  command = apply
  variables {
    subnet_id = "subnet-22222222"
  }
  assert {
    condition     = aws_instance.this.subnet_id == "subnet-22222222" && aws_security_group.this.vpc_id == "vpc-11111111"
    error_message = "subnet_id and its VPC must be used"
  }
}

run "outputs_name_region_and_instance" {
  command = apply
  variables {
    cli_prefix = "wrapper exec --"
  }
  assert {
    condition     = output.stop_command == "wrapper exec -- ec2 stop-instances --region eu-west-3 --instance-ids i-00000000000000000"
    error_message = "stop command"
  }
}

run "a_passed_retire_after_is_refused" {
  command = plan
  variables {
    retire_after = "2000-01-01"
  }
  expect_failures = [aws_instance.this]
}

run "a_deny_attached_to_nothing_is_refused" {
  command = plan
  variables {
    deny_attach_groups = []
    deny_attach_roles  = []
  }
  expect_failures = [aws_instance.this]
}

run "a_malformed_operator_arn_is_refused" {
  command = plan
  variables {
    operator_principal_arn = "operator"
  }
  expect_failures = [var.operator_principal_arn]
}

run "a_host_with_a_data_volume" {
  command = apply
  variables {
    data_volume_gb = 200
  }
  assert {
    condition     = aws_ebs_volume.data[0].availability_zone == var.az
    error_message = "the data volume's zone comes from az, not from the instance"
  }
}

# The zone of a host that is to be replaced is not known in the plan, and a volume whose zone
# is not known is replaced with it. The assertion needs a known zone.
run "replacing_the_host_keeps_its_data_volume" {
  command = plan
  plan_options {
    replace = [aws_instance.this]
  }
  variables {
    data_volume_gb = 200
  }
  assert {
    condition     = aws_ebs_volume.data[0].availability_zone == var.az
    error_message = "replacing the host must keep its data volume"
  }
}

run "the_data_volume_is_in_the_given_subnets_zone" {
  command = plan
  variables {
    name           = "example-host-2"
    subnet_id      = "subnet-22222222"
    data_volume_gb = 200
  }
  assert {
    condition     = aws_ebs_volume.data[0].availability_zone == "eu-west-3c"
    error_message = "the data volume must be in the zone of subnet_id"
  }
}

run "only_the_zones_default_subnet_is_looked_up" {
  command = plan
  assert {
    condition     = contains([for f in data.aws_subnets.default[0].filter : f.name if contains(f.values, "true")], "default-for-az")
    error_message = "the lookup must leave one subnet, whatever others the zone has"
  }
}

run "a_wildcard_operator_arn_is_refused" {
  command = plan
  variables {
    operator_principal_arn = "arn:aws:iam::000000000000:user/*"
  }
  expect_failures = [var.operator_principal_arn]
}

run "an_operator_arn_that_is_no_user_or_role_is_refused" {
  command = plan
  variables {
    operator_principal_arn = "arn:aws:iam::000000000000:root"
  }
  expect_failures = [var.operator_principal_arn]
}
