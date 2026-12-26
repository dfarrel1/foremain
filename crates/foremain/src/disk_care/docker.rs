//! Docker's own garbage: old build cache, untagged images no container
//! uses, unnamed volumes no container uses.

/// Docker is installed and its service is not running.
pub fn not_running(stderr: &str) -> bool {
    stderr.contains("Cannot connect to the Docker daemon")
}
