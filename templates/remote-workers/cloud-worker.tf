# Generic nested-KVM build/test worker.
# Credential-less, SSM-only, stops automatically when idle.

variable "cloud_worker_enabled" {
  description = "Enable the nested-KVM build/test runner."
  type        = bool
  default     = false
}

variable "cloud_worker_retire_after" {
  description = "Date after which the host is deleted (YYYY-MM-DD). Required when the host is enabled; no default."
  type        = string
  default     = null
}

variable "cloud_worker_instance_type" {
  description = "M8i/C8i/R8i instance type with nested virtualization."
  type        = string
  default     = "m8i.8xlarge"
}

module "cloud_worker" {
  source = "./modules/dev-host"

  name                  = "cloud-worker"
  role                  = "dev-driver"
  description           = "Temporary nested-KVM build and test runner. Credential-less: stop or destroy when idle."
  owner                 = var.owner
  retire_after          = var.cloud_worker_retire_after
  host_count            = var.cloud_worker_enabled ? 1 : 0
  instance_type         = var.cloud_worker_instance_type
  root_volume_gb        = 300
  az                    = var.az
  nested_virtualization = true
  idle_stop_minutes     = 180
  user_data             = file("${path.module}/cloud-worker-user-data.yaml")
}

output "cloud_worker_instance_id" {
  value = try(one(module.cloud_worker.instance_ids), null)
}
