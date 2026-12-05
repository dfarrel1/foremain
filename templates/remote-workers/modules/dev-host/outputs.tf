output "instance_ids" {
  description = "EC2 instance IDs created by this module."
  value       = aws_instance.this[*].id
}
