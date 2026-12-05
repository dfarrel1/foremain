terraform {
  required_version = ">= 1.10"

  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "~> 6.34"
    }
    cloudinit = {
      source  = "hashicorp/cloudinit"
      version = "~> 2.3"
    }
  }

  # Remote state, never local: a partial S3 backend whose bucket, key and
  # region come from backend.hcl (copy backend.hcl.example). Locking is
  # S3-native (use_lockfile).
  #   terraform init -backend-config=backend.hcl
  backend "s3" {}
}

variable "aws_account_id" {
  description = "AWS account ID fuse — refuses apply unless credentials target this exact account."
  type        = string
}

variable "aws_region" {
  description = "AWS region for the hosts. No default: choose the region yourself."
  type        = string
}

variable "az" {
  description = "Availability zone within aws_region that offers the chosen instance types."
  type        = string
}

variable "owner" {
  description = "Owning team tag (never a personal email)."
  type        = string
  default     = "platform-team"
}

provider "aws" {
  allowed_account_ids = [var.aws_account_id]
  region              = var.aws_region
}
