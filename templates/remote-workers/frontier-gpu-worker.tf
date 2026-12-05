# Generic temporary multi-GPU frontier MoE study host.
# Disabled by default; carries BOTH idle stop AND a hard 3-hour
# on-host auto-shutdown timer so a high-hourly-rate node can never be left up.

variable "frontier_gpu_enabled" {
  description = "Explicitly opt in for short (<3h) benchmark studies; set back to false immediately to destroy."
  type        = bool
  default     = false
}

variable "frontier_gpu_retire_after" {
  description = "Date after which the host is deleted (YYYY-MM-DD). Required when the host is enabled; no default."
  type        = string
  default     = null
}

variable "frontier_gpu_instance_type" {
  description = "8x GPU instance. The total GPU memory must hold the model's weights plus KV cache: a ~671B-parameter MoE in FP8 is ~700 GB of weights, more than p5.48xlarge's 640 GB (8x H100); p5e.48xlarge (8x H200, 1128 GB) holds it."
  type        = string
  default     = "p5e.48xlarge"
}

module "frontier_gpu_worker" {
  source = "./modules/dev-host"

  name                  = "frontier-gpu-worker"
  role                  = "frontier-study"
  description           = "Temporary multi-GPU open-weights study host with a 3 hour power-off timer. vLLM on loopback 127.0.0.1:8000 reached over SSM only."
  owner                 = var.owner
  retire_after          = var.frontier_gpu_retire_after
  host_count            = var.frontier_gpu_enabled ? 1 : 0
  instance_type         = var.frontier_gpu_instance_type
  root_volume_gb        = 1500
  az                    = var.az
  nested_virtualization = false
  idle_stop_minutes     = 60
  idle_busy_pattern     = "pip install|vllm"
  user_data             = file("${path.module}/frontier-gpu-worker-user-data.yaml")
}

output "frontier_gpu_instance_id" {
  value = try(one(module.frontier_gpu_worker.instance_ids), null)
}

output "frontier_gpu_tunnel_command" {
  value = var.frontier_gpu_enabled ? "aws ssm start-session --region ${var.aws_region} --target ${one(module.frontier_gpu_worker.instance_ids)} --document-name AWS-StartPortForwardingSession --parameters '{\"portNumber\":[\"8000\"],\"localPortNumber\":[\"8000\"]}'" : null
}
