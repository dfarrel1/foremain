variable "name" {
  description = "Instance name; also the prefix of every resource this module creates."
  type        = string
  validation {
    condition     = can(regex("^[a-z0-9][a-z0-9-]{0,40}$", var.name))
    error_message = "name: lower-case letters, digits and hyphens, at most 41 characters."
  }
}

variable "role" {
  description = "Value of the Role tag."
  type        = string
}

variable "owner" {
  description = "Value of the Owner tag."
  type        = string
}

variable "description" {
  description = "Value of the Description tag. IAM tags accept letters, digits, spaces and _ . : / = + - @ only."
  type        = string
  validation {
    condition     = can(regex("^[A-Za-z0-9 _.:/=+@-]*$", var.description))
    error_message = "description: letters, digits, spaces and _ . : / = + - @ only."
  }
}

variable "managed_by" {
  description = "Value of the ManagedBy tag."
  type        = string
  default     = "terraform"
}

variable "retire_after" {
  description = "Date (YYYY-MM-DD) after which a plan refuses this host."
  type        = string
  validation {
    condition     = can(regex("^[0-9]{4}-[0-9]{2}-[0-9]{2}$", var.retire_after))
    error_message = "retire_after: a date, YYYY-MM-DD."
  }
}

variable "instance_type" {
  description = "EC2 instance type."
  type        = string
}

variable "architecture" {
  description = "Image architecture: x86_64 or arm64."
  type        = string
  validation {
    condition     = contains(["x86_64", "arm64"], var.architecture)
    error_message = "architecture: x86_64 or arm64."
  }
}

variable "os_image" {
  description = "The image to boot: the owners to search and a name pattern; the most recent match is used at first boot only."
  type = object({
    owners = list(string)
    name   = string
  })
}

variable "root_volume_gb" {
  description = "Root volume size in GB (gp3, encrypted)."
  type        = number
}

variable "data_volume_gb" {
  description = "Size in GB of a separate encrypted gp3 data volume; 0 for none."
  type        = number
  default     = 0
}

variable "subnet_id" {
  description = "Subnet to place the host in. When null, the default VPC's default subnet in az."
  type        = string
  default     = null
}

variable "az" {
  description = "Availability zone of the host and its data volume when subnet_id is null; with subnet_id, both are in that subnet's zone."
  type        = string
}

variable "operator_principal_arn" {
  description = "The one IAM user or role, named in full, the deny policy admits to sessions, commands, keys, images, snapshots and volume detach on this host."
  type        = string
  validation {
    condition     = can(regex("^arn:aws[a-z-]*:iam::[0-9]{12}:(user|role)/[^*?]+$", var.operator_principal_arn))
    error_message = "operator_principal_arn: the ARN of one IAM user or role, with no wildcard."
  }
}

variable "deny_attach_groups" {
  description = "IAM groups the deny policy is attached to."
  type        = list(string)
}

variable "deny_attach_roles" {
  description = "IAM roles the deny policy is attached to."
  type        = list(string)
}

variable "role_deny_actions" {
  description = "Actions the instance role is denied, beyond parameter and secret reads, which are always denied."
  type        = list(string)
  default     = []
}

variable "ingress" {
  description = "Inbound rules. None by default."
  type = list(object({
    description = string
    cidr_ipv4   = string
    ip_protocol = string
    from_port   = number
    to_port     = number
  }))
  default = []
}

variable "user_data" {
  description = "First-boot file (cloud-config); read at first boot only. Null for none."
  type        = string
  default     = null
}

variable "cli_prefix" {
  description = "Command that the session, start and stop command outputs begin with (for example a credential wrapper before aws)."
  type        = string
  default     = "aws"
}

variable "extra_tags" {
  description = "Tags added to every resource."
  type        = map(string)
  default     = {}
}
