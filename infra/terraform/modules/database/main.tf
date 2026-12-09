locals {
  pause_after_seconds = var.capacity.min == 0 ? var.capacity.pause_after_seconds : null
}

resource "aws_db_subnet_group" "this" {
  name       = var.name
  subnet_ids = var.subnets
}

resource "aws_security_group" "this" {
  name        = "${var.name}-database"
  description = "PostgreSQL of ${var.name}, reachable only from its clients"
  vpc_id      = var.network
}

resource "aws_vpc_security_group_ingress_rule" "client" {
  for_each = var.clients

  security_group_id            = aws_security_group.this.id
  referenced_security_group_id = each.value
  description                  = "PostgreSQL from ${each.key}"
  ip_protocol                  = "tcp"
  from_port                    = 5432
  to_port                      = 5432
}

resource "aws_kms_key" "storage" {
  description             = "Encrypts the storage of the database ${var.name}"
  enable_key_rotation     = true
  deletion_window_in_days = 7
}

resource "aws_rds_cluster_parameter_group" "this" {
  name        = var.name
  family      = "aurora-postgresql${split(".", var.engine_version)[0]}"
  description = "The settings of the database ${var.name}"

  parameter {
    name  = "jit"
    value = "0"
  }
}

resource "aws_rds_cluster" "this" {
  cluster_identifier              = var.name
  engine                          = "aurora-postgresql"
  engine_mode                     = "provisioned"
  engine_version                  = var.engine_version
  master_username                 = var.administrator
  manage_master_user_password     = true
  storage_encrypted               = true
  kms_key_id                      = aws_kms_key.storage.arn
  db_subnet_group_name            = aws_db_subnet_group.this.name
  db_cluster_parameter_group_name = aws_rds_cluster_parameter_group.this.name
  vpc_security_group_ids          = [aws_security_group.this.id]
  backup_retention_period         = var.backup_days
  copy_tags_to_snapshot           = true
  deletion_protection             = var.kept_after_destroy
  skip_final_snapshot             = !var.kept_after_destroy
  final_snapshot_identifier       = var.kept_after_destroy ? "${var.name}-final" : null

  serverlessv2_scaling_configuration {
    min_capacity             = var.capacity.min
    max_capacity             = var.capacity.max
    seconds_until_auto_pause = local.pause_after_seconds
  }
}

resource "aws_rds_cluster_instance" "writer" {
  identifier           = "${var.name}-1"
  cluster_identifier   = aws_rds_cluster.this.id
  engine               = aws_rds_cluster.this.engine
  engine_version       = aws_rds_cluster.this.engine_version
  instance_class       = "db.serverless"
  db_subnet_group_name = aws_db_subnet_group.this.name
  publicly_accessible  = false

  performance_insights_enabled          = true
  performance_insights_retention_period = 7
  performance_insights_kms_key_id       = aws_kms_key.storage.arn
}
