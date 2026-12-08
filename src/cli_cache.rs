use clap::{Args, Subcommand};

#[derive(Args)]
pub struct CacheArguments {
    #[command(subcommand)]
    pub command: CacheCommand,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Subcommand)]
pub enum CacheCommand {
    /// Remove all cached files.
    Clear,
    /// List the cached files with their size and age.
    List,
}
