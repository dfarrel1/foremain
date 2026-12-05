variable "name" {
  description = "Unique lowercase name for the host set, security group, role and alarm."
  type        = string
}

variable "role" {
  description = "Short role tag (dev-driver, dev-inference, frontier-study)."
  type        = string
}

variable "description" {
  description = "Description tag: one plain sentence saying what the hosts are and that they are temporary. Letters, digits, spaces and _ . : / = + - @ only: it is also a tag on an IAM role, and IAM refuses any other character (no apostrophe, comma, semicolon, parenthesis or angle bracket)."
  type        = string

  validation {
    condition     = can(regex("^[A-Za-z0-9 _.:/=+@-]{1,256}$", var.description))
    error_message = "description may hold letters, digits, spaces and _ . : / = + - @ only, 256 characters at most (IAM tag rule)."
  }
}

variable "owner" {
  description = "Owning team tag (never an email address)."
  type        = string

  validation {
    condition     = can(regex("^[A-Za-z0-9 _.:/=+@-]{1,256}$", var.owner))
    error_message = "owner may hold letters, digits, spaces and _ . : / = + - @ only (IAM tag rule)."
  }
}

variable "managed_by" {
  description = "ManagedBy tag: the Terraform tree that owns these resources."
  type        = string
  default     = "terraform"
}

variable "retire_after" {
  description = "Date after which the host is deleted (YYYY-MM-DD). Required when host_count > 0."
  type        = string
  default     = null
}

variable "host_count" {
  description = "Number of hosts (0 destroys cleanly)."
  type        = number
  default     = 1
}

variable "instance_type" {
  description = "EC2 x86_64 instance type."
  type        = string
}

variable "root_volume_gb" {
  description = "Encrypted gp3 root volume size in GB."
  type        = number
}

variable "az" {
  description = "Availability zone in the active provider region."
  type        = string
}

variable "nested_virtualization" {
  description = "Enable /dev/kvm nested virtualization (M8i/C8i/R8i)."
  type        = bool
  default     = false
}

variable "idle_stop_minutes" {
  description = "Minutes with nothing using a host before it powers itself off (instance stops, disk stays). 0 disables the on-host idle stop."
  type        = number
  default     = 120
}

variable "idle_max_session_hours" {
  description = "An SSH or SSM session (port forwards included) counts as use only while younger than this, so a forgotten session cannot hold a host up."
  type        = number
  default     = 4
}

variable "idle_busy_pattern" {
  description = "pgrep -f pattern of a process that counts as use (for example a CI job runner). Empty: none."
  type        = string
  default     = ""

  validation {
    condition     = !strcontains(var.idle_busy_pattern, "'")
    error_message = "idle_busy_pattern may not contain a single quote."
  }
}

variable "idle_max_busy_hours" {
  description = "A busy process counts as use only while younger than this, so a hung job cannot hold a host up."
  type        = number
  default     = 12
}

variable "user_data" {
  description = "Cloud-init user-data script (must hold zero credentials)."
  type        = string
  default     = null
}

variable "extra_tags" {
  description = "Optional additional resource tags."
  type        = map(string)
  default     = {}
}
