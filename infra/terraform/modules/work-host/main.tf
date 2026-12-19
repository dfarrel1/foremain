# A work host: one cloud instance that runs agent sessions (foremAIn design, section 47).
# No inbound port by default, IMDSv2 only, encrypted disks, an instance role that reaches
# only its session transport and never reads a parameter or secret, and a deny policy that
# keeps the groups and roles it is attached to out of the host, all but one principal. No idle
# stop: agent sessions run for days.

data "aws_region" "current" {}
data "aws_caller_identity" "current" {}
data "aws_partition" "current" {}

locals {
  tags = merge(var.extra_tags, {
    Service     = var.name
    Role        = var.role
    Owner       = var.owner
    Description = var.description
    RetireAfter = var.retire_after
    ExpiresAt   = "${var.retire_after}T00:00:00Z"
    ManagedBy   = var.managed_by
  })
  region     = data.aws_region.current.region
  account_id = data.aws_caller_identity.current.account_id
  partition  = data.aws_partition.current.partition
  volume_arn = "arn:${local.partition}:ec2:${local.region}:${local.account_id}:volume"
  subnet_id  = var.subnet_id != null ? var.subnet_id : data.aws_subnets.default[0].ids[0]
  # Known before the instance exists. A zone read from the instance is unknown while the
  # instance is replaced, and the data volume would be destroyed with it.
  data_volume_az = var.subnet_id != null ? data.aws_subnet.given[0].availability_zone : var.az
  vpc_id         = var.subnet_id != null ? data.aws_subnet.given[0].vpc_id : data.aws_vpc.default[0].id
}

data "aws_ami" "this" {
  most_recent = true
  owners      = var.os_image.owners

  filter {
    name   = "name"
    values = [var.os_image.name]
  }
  filter {
    name   = "architecture"
    values = [var.architecture]
  }
  filter {
    name   = "virtualization-type"
    values = ["hvm"]
  }
}

data "aws_subnet" "given" {
  count = var.subnet_id != null ? 1 : 0
  id    = var.subnet_id
}

data "aws_vpc" "default" {
  count   = var.subnet_id == null ? 1 : 0
  default = true
}

data "aws_subnets" "default" {
  count = var.subnet_id == null ? 1 : 0
  filter {
    name   = "vpc-id"
    values = [data.aws_vpc.default[0].id]
  }
  filter {
    name   = "availability-zone"
    values = [var.az]
  }
  # One per zone at most, so a subnet added later never moves, and so replaces, the host.
  filter {
    name   = "default-for-az"
    values = ["true"]
  }
}

resource "aws_security_group" "this" {
  name        = "${var.name}-sg"
  description = "Work host ${var.name}: egress only unless ingress is set"
  vpc_id      = local.vpc_id
  tags        = merge(local.tags, { Name = "${var.name}-sg" })
}

resource "aws_vpc_security_group_egress_rule" "all" {
  security_group_id = aws_security_group.this.id
  cidr_ipv4         = "0.0.0.0/0"
  ip_protocol       = "-1"
}

resource "aws_vpc_security_group_ingress_rule" "this" {
  for_each          = { for i, r in var.ingress : tostring(i) => r }
  security_group_id = aws_security_group.this.id
  description       = each.value.description
  cidr_ipv4         = each.value.cidr_ipv4
  ip_protocol       = each.value.ip_protocol
  from_port         = each.value.from_port
  to_port           = each.value.to_port
}

resource "aws_iam_role" "this" {
  name = "${var.name}-role"
  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Action    = "sts:AssumeRole"
      Effect    = "Allow"
      Principal = { Service = "ec2.amazonaws.com" } # no-personal: allow
    }]
  })
  tags = local.tags
}

resource "aws_iam_role_policy_attachment" "ssm" {
  role       = aws_iam_role.this.name
  policy_arn = "arn:${local.partition}:iam::aws:policy/AmazonSSMManagedInstanceCore"
}

resource "aws_iam_role_policy" "deny" {
  name = "work-host-denies"
  role = aws_iam_role.this.name
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = concat(
      [{
        Sid      = "NoParameterOrSecretReads"
        Effect   = "Deny"
        Action   = ["ssm:GetParameter", "ssm:GetParameters", "ssm:GetParametersByPath", "ssm:GetParameterHistory", "secretsmanager:GetSecretValue"]
        Resource = "*"
      }],
      length(var.role_deny_actions) == 0 ? [] : [{
        Sid      = "DeploymentDenies"
        Effect   = "Deny"
        Action   = var.role_deny_actions
        Resource = "*"
      }],
    )
  })
}

resource "aws_iam_instance_profile" "this" {
  name = "${var.name}-profile"
  role = aws_iam_role.this.name
  tags = local.tags
}

resource "aws_instance" "this" {
  ami                                  = data.aws_ami.this.id
  instance_type                        = var.instance_type
  subnet_id                            = local.subnet_id
  vpc_security_group_ids               = [aws_security_group.this.id]
  iam_instance_profile                 = aws_iam_instance_profile.this.name
  instance_initiated_shutdown_behavior = "stop"
  user_data                            = var.user_data

  metadata_options {
    http_endpoint               = "enabled"
    http_tokens                 = "required"
    http_put_response_hop_limit = 1
  }

  root_block_device {
    volume_type = "gp3"
    volume_size = var.root_volume_gb
    encrypted   = true
    tags        = merge(local.tags, { Name = "${var.name}-root" })
  }

  # A new image or an edited first-boot file must not replace a host and its disk: both
  # are read at first boot only. Replace on purpose with terraform apply -replace=<address>.
  lifecycle {
    ignore_changes = [ami, user_data]

    precondition {
      condition     = timecmp(plantimestamp(), "${var.retire_after}T23:59:59Z") <= 0
      error_message = "${var.name} passed its retire_after date (${var.retire_after}): destroy it, or set a later date on purpose."
    }
    precondition {
      condition     = length(var.deny_attach_groups) + length(var.deny_attach_roles) > 0
      error_message = "Set deny_attach_groups or deny_attach_roles: a deny policy attached to nothing keeps nobody out."
    }
  }

  tags = merge(local.tags, { Name = var.name })
}

resource "aws_ebs_volume" "data" {
  count             = var.data_volume_gb > 0 ? 1 : 0
  availability_zone = local.data_volume_az
  size              = var.data_volume_gb
  type              = "gp3"
  encrypted         = true
  tags              = merge(local.tags, { Name = "${var.name}-data" })
}

resource "aws_volume_attachment" "data" {
  count       = var.data_volume_gb > 0 ? 1 : 0
  device_name = "/dev/sdf"
  volume_id   = aws_ebs_volume.data[0].id
  instance_id = aws_instance.this.id
}

resource "aws_iam_policy" "operator_only" {
  name        = "${var.name}-operator-only"
  description = "Deny shell, command, SSH key, snapshot, image and volume access to work host ${var.name}, for the groups and roles it is attached to, except one principal."
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Sid    = "OnlyTheOperatorGetsIn"
      Effect = "Deny"
      Action = [
        "ssm:StartSession",
        "ssm:SendCommand",
        "ssm:CreateAssociation",
        "ssm:UpdateAssociation",
        "ec2-instance-connect:SendSSHPublicKey",
        "ec2-instance-connect:SendSerialConsoleSSHPublicKey",
        "ec2:ModifyInstanceAttribute",
        "ec2:AssociateIamInstanceProfile",
        "ec2:ReplaceIamInstanceProfileAssociation",
        "ec2:CreateReplaceRootVolumeTask",
        "ec2:CreateImage",
        "ec2:CreateSnapshots",
        "ec2:CreateSnapshot",
        "ec2:DetachVolume",
      ]
      Resource = concat(
        [aws_instance.this.arn, "${local.volume_arn}/${aws_instance.this.root_block_device[0].volume_id}"],
        [for v in aws_ebs_volume.data : "${local.volume_arn}/${v.id}"],
      )
      Condition = {
        ArnNotEquals = { "aws:PrincipalArn" = var.operator_principal_arn }
      }
    }]
  })
  tags = local.tags
}

resource "aws_iam_group_policy_attachment" "operator_only" {
  for_each   = toset(var.deny_attach_groups)
  group      = each.value
  policy_arn = aws_iam_policy.operator_only.arn
}

resource "aws_iam_role_policy_attachment" "operator_only" {
  for_each   = toset(var.deny_attach_roles)
  role       = each.value
  policy_arn = aws_iam_policy.operator_only.arn
}
