terraform {
  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = ">= 6.34"
    }
    cloudinit = {
      source  = "hashicorp/cloudinit"
      version = ">= 2.3"
    }
  }
}

locals {
  enabled      = var.host_count > 0
  retire_after = coalesce(var.retire_after, "unset")
  tags = merge(var.extra_tags, {
    Service     = var.name
    Role        = var.role
    Owner       = var.owner
    Description = var.description
    RetireAfter = local.retire_after
    ExpiresAt   = "${local.retire_after}T00:00:00Z"
    ManagedBy   = var.managed_by
  })
  host_names = [for i in range(var.host_count) : var.host_count == 1 ? var.name : "${var.name}-${i + 1}"]
}

data "aws_ami" "ubuntu" {
  count       = local.enabled ? 1 : 0
  most_recent = true
  owners      = ["099720109477"] # Canonical

  filter {
    name   = "name"
    values = ["ubuntu/images/hvm-ssd-gp3/ubuntu-noble-24.04-amd64-server-*"]
  }
  filter {
    name   = "architecture"
    values = ["x86_64"]
  }
  filter {
    name   = "virtualization-type"
    values = ["hvm"]
  }
}

data "aws_vpc" "default" {
  count   = local.enabled ? 1 : 0
  default = true
}

data "aws_subnets" "az" {
  count = local.enabled ? 1 : 0
  filter {
    name   = "vpc-id"
    values = [data.aws_vpc.default[0].id]
  }
  filter {
    name   = "availability-zone"
    values = [var.az]
  }
}

resource "aws_security_group" "this" {
  count       = local.enabled ? 1 : 0
  name        = "${var.name}-sg"
  description = "SSM-only egress security group for ${var.name} (zero inbound ports)"
  vpc_id      = data.aws_vpc.default[0].id
  tags        = merge(local.tags, { Name = "${var.name}-sg" })
}

resource "aws_vpc_security_group_egress_rule" "all" {
  count             = local.enabled ? 1 : 0
  security_group_id = aws_security_group.this[0].id
  cidr_ipv4         = "0.0.0.0/0"
  ip_protocol       = "-1"
}

resource "aws_iam_role" "this" {
  count = local.enabled ? 1 : 0
  name  = "${var.name}-ssm-role"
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
  count      = local.enabled ? 1 : 0
  role       = aws_iam_role.this[0].name
  policy_arn = "arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore"
}

resource "aws_iam_instance_profile" "this" {
  count = local.enabled ? 1 : 0
  name  = "${var.name}-ssm-profile"
  role  = aws_iam_role.this[0].name
  tags  = local.tags
}

# First boot = the host's own cloud-config, plus the on-host idle stop when
# idle_stop_minutes > 0. The idle stop runs on the host so it needs no CloudWatch
# alarm: an alarm on CPUUtilization stops a host minutes after a start (it reuses
# datapoints from before the stop) and cannot tell a quiet build stage from no work.
data "cloudinit_config" "this" {
  count         = local.enabled ? 1 : 0
  gzip          = false
  base64_encode = false

  dynamic "part" {
    for_each = var.user_data == null ? [] : [var.user_data]
    content {
      filename     = "host.cfg"
      content_type = "text/cloud-config"
      content      = part.value
    }
  }

  dynamic "part" {
    for_each = var.idle_stop_minutes > 0 ? [1] : []
    content {
      filename     = "idle-stop.sh"
      content_type = "text/x-shellscript"
      content = templatefile("${path.module}/files/idle-stop.sh.tftpl", {
        idle_minutes      = var.idle_stop_minutes
        max_session_hours = var.idle_max_session_hours
        max_busy_hours    = var.idle_max_busy_hours
        busy_pattern      = var.idle_busy_pattern
      })
    }
  }
}

resource "aws_instance" "this" {
  count                                = var.host_count
  ami                                  = data.aws_ami.ubuntu[0].id
  instance_type                        = var.instance_type
  subnet_id                            = data.aws_subnets.az[0].ids[0]
  vpc_security_group_ids               = [aws_security_group.this[0].id]
  iam_instance_profile                 = aws_iam_instance_profile.this[0].name
  instance_initiated_shutdown_behavior = "stop"
  user_data                            = data.cloudinit_config.this[0].rendered

  metadata_options {
    http_endpoint               = "enabled"
    http_tokens                 = "required"
    http_put_response_hop_limit = 1
  }

  root_block_device {
    volume_type = "gp3"
    volume_size = var.root_volume_gb
    encrypted   = true
  }

  dynamic "cpu_options" {
    for_each = var.nested_virtualization ? [1] : []
    content {
      nested_virtualization = "enabled"
    }
  }

  # A new Canonical image or an edited first-boot file must not replace a host
  # (and its disk): both are read at first boot only. Replace on purpose with
  # terraform apply -replace=<address>.
  lifecycle {
    ignore_changes = [ami, user_data]

    precondition {
      condition     = can(regex("^[0-9]{4}-[0-9]{2}-[0-9]{2}$", local.retire_after))
      error_message = "Set retire_after (YYYY-MM-DD) for ${var.name} before enabling it."
    }
  }

  tags = merge(local.tags, { Name = local.host_names[count.index] })
}
