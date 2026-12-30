# Builds the images of this fork, see .github/workflows/images.yml.
#   docker buildx bake -f fork/docker-bake.hcl

variable "REGISTRY" { default = "ghcr.io/acul021" }
variable "VERSION" { default = "dev" }
variable "REVISION" { default = "" }

group "default" {
  targets = ["windmill", "extra"]
}

target "common" {
  context   = "."
  platforms = ["linux/amd64"]
  args = {
    # Never add enterprise, private or no_auth here.
    features = "oss,jemalloc"
    # Fat debug info and link time optimization need more memory and disk than
    # the GitHub runner has.
    CARGO_PROFILE_RELEASE_LTO   = "off"
    CARGO_PROFILE_RELEASE_DEBUG = "0"
  }
  labels = {
    "org.opencontainers.image.source"   = "https://github.com/acul021/windmill"
    "org.opencontainers.image.version"  = VERSION
    "org.opencontainers.image.revision" = REVISION
    "org.opencontainers.image.licenses" = "AGPL-3.0-only"
  }
}

# Server and worker.
target "windmill" {
  inherits = ["common"]
  tags     = tags("windmill")
}

# Only the base of "extra", never published.
target "slim" {
  inherits = ["common"]
  target   = "slim"
}

# Language servers for the editor. Upstream builds this on its enterprise
# image, we build it on our own.
target "extra" {
  inherits   = ["common"]
  dockerfile = "docker/DockerfileExtra"
  contexts   = { slim = "target:slim" }
  args       = { BASE_IMAGE = "slim" }
  tags       = tags("windmill-extra")
}

function "tags" {
  params = [name]
  result = compact([
    "${REGISTRY}/${name}:latest",
    "${REGISTRY}/${name}:${VERSION}",
    REVISION == "" ? "" : "${REGISTRY}/${name}:sha-${substr(REVISION, 0, 7)}",
  ])
}
