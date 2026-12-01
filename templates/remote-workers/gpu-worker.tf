# Generic single-GPU open-weights worker.
# Loopback-only Ollama (127.0.0.1:11434), reached strictly via SSM port-forwarding.

variable "gpu_worker_enabled" {
  description = "Enable the single-GPU open-weights worker."
  type        = bool
  default     = false
}

variable "gpu_worker_retire_after" {
  description = "Date after which the host is deleted (YYYY-MM-DD). Required when the host is enabled; no default."
  type        = string
  default     = null
}

variable "gpu_worker_instance_type" {
  description = "Single-GPU instance (g6e.2xlarge = 1x L40S 48 GB VRAM, 64 GiB RAM)."
  type        = string
  default     = "g6e.2xlarge"
}

module "gpu_worker" {
  source = "./modules/dev-host"

  name                  = "gpu-worker"
  role                  = "dev-inference"
  description           = "Temporary single-GPU open-weights model host. Ollama on loopback 127.0.0.1:11434 reached over SSM only."
  owner                 = var.owner
  retire_after          = var.gpu_worker_retire_after
  host_count            = var.gpu_worker_enabled ? 1 : 0
  instance_type         = var.gpu_worker_instance_type
  root_volume_gb        = 300
  az                    = var.az
  nested_virtualization = false
  idle_stop_minutes     = 120
  idle_busy_pattern     = "ollama pull"
  user_data             = file("${path.module}/gpu-worker-user-data.yaml")
}

output "gpu_worker_instance_id" {
  value = try(one(module.gpu_worker.instance_ids), null)
}

output "gpu_worker_tunnel_command" {
  value = var.gpu_worker_enabled ? "aws ssm start-session --region ${var.aws_region} --target ${one(module.gpu_worker.instance_ids)} --document-name AWS-StartPortForwardingSession --parameters '{\"portNumber\":[\"11434\"],\"localPortNumber\":[\"11434\"]}'" : null
}
