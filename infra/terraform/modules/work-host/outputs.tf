output "instance_id" {
  description = "The instance id (the session target)."
  value       = aws_instance.this.id
}

output "instance_arn" {
  description = "The instance ARN."
  value       = aws_instance.this.arn
}

output "role_name" {
  description = "The instance role's name, for a deployment's own role policy."
  value       = aws_iam_role.this.name
}

output "root_volume_id" {
  description = "The root volume id."
  value       = aws_instance.this.root_block_device[0].volume_id
}

output "data_volume_id" {
  description = "The data volume id, or null when data_volume_gb is 0."
  value       = one(aws_ebs_volume.data[*].id)
}

output "operator_only_policy_arn" {
  description = "The deny policy's ARN."
  value       = aws_iam_policy.operator_only.arn
}

output "session_command" {
  description = "A shell on the host through the session transport (the operator only)."
  value       = "${var.cli_prefix} ssm start-session --region ${local.region} --target ${aws_instance.this.id}"
}

output "start_command" {
  description = "Start the host after a stop."
  value       = "${var.cli_prefix} ec2 start-instances --region ${local.region} --instance-ids ${aws_instance.this.id}"
}

output "stop_command" {
  description = "Stop the host; its disks stay and compute billing ends."
  value       = "${var.cli_prefix} ec2 stop-instances --region ${local.region} --instance-ids ${aws_instance.this.id}"
}
