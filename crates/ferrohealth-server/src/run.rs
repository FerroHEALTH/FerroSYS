// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The run path every FerroHEALTH binary shares: the command line parsed,
//! the runtime started, the product's job run on it, and a failure written
//! with its whole cause chain.
//!
//! A product keeps its own parser and every subcommand body; [`Run`] holds
//! what is the same around them. [`Failure::refused_configuration`] and
//! [`Failure::not_up`] are the two failures of a configuration that does not
//! load, which `cli::Common::refused` picks between for its job, and
//! [`config_check`] is the whole `config check` job over the loaded tree:
//!
//! ```
//! use std::process::ExitCode;
//!
//! use clap::{Parser, Subcommand};
//! use ferrohealth_server::cli::{Common, ConfigArgs};
//! use ferrohealth_server::run::{EXIT_CONFIG, Failure, Run};
//!
//! #[derive(Debug, Parser)]
//! struct Cli {
//!     #[command(flatten)]
//!     config: ConfigArgs,
//!     #[command(subcommand)]
//!     command: Command,
//! }
//!
//! #[derive(Debug, Subcommand)]
//! enum Command {
//!     #[command(flatten)]
//!     Common(Common),
//!     /// A job of the product's own.
//!     Migrate,
//! }
//!
//! let code = Run::new("ferrosys").run(["ferrosys", "migrate"], |cli: Cli| async move {
//!     match cli.command {
//!         Command::Migrate => Ok(ExitCode::SUCCESS),
//!         Command::Common(common) => {
//!             let refused = std::io::Error::other("server.listen is not an address");
//!             let failure = common.refused(refused);
//!             assert_eq!(EXIT_CONFIG, failure.code());
//!             Err(failure)
//!         }
//!     }
//! });
//! assert_eq!(ExitCode::SUCCESS, code);
//! ```
//!
//! No specification governs this: our own design, with the exit codes of
//! clap and of `sysexits(3)`.

use std::error::Error;
use std::ffi::OsString;
use std::fmt::{self, Write as _};
use std::io::{self, Write};
use std::num::NonZeroU8;
use std::process::ExitCode;

use clap::Parser;
use ferrohealth_config::loader::Loaded;
use ferrohealth_config::report::check_report;
use serde::Serialize;

/// The exit code of a configuration the binary refuses to start on.
///
/// `EX_CONFIG` from `sysexits(3)`
/// (<https://man.freebsd.org/cgi/man.cgi?query=sysexits>), so an
/// orchestrator tells a bad configuration from a failure to serve.
pub const EXIT_CONFIG: NonZeroU8 = NonZeroU8::MIN.saturating_add(77);

/// The exit code of a failure that names no code of its own.
pub const EXIT_FAILURE: NonZeroU8 = NonZeroU8::MIN;

/// The run path of one binary: its name in every line it writes, and the
/// runtime its job runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub struct Run {
    name: &'static str,
    thread_stack_size: Option<usize>,
}

impl Run {
    /// The run path of the binary `name`, which opens every line it writes
    /// to standard error.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            thread_stack_size: None,
        }
    }

    /// Gives every runtime thread, the workers and the blocking pool alike,
    /// a stack of `bytes` in the place of tokio's default.
    pub const fn thread_stack_size(mut self, bytes: usize) -> Self {
        self.thread_stack_size = Some(bytes);
        self
    }

    /// Parses `args` as `C`, runs `dispatch` on a multi-threaded runtime and
    /// returns the process exit code.
    ///
    /// `args` is the whole argument vector, the program name included, so
    /// clap reports usage under the right name. Help and the version go to
    /// standard output and exit 0; a usage error goes to standard error and
    /// exits with clap's code. The runtime has every driver on. The exit
    /// code is the one `dispatch` returns, or, for a [`Failure`], the line
    /// `<name>: <context>: <cause chain>` on standard error and the
    /// failure's code. A runtime that cannot start is such a failure, with
    /// the context `cannot start the runtime` and exit 1.
    ///
    /// The job must start no runtime of its own: tokio refuses one inside
    /// another.
    ///
    /// Before the job runs, [`crate::tls::provider`] becomes the rustls
    /// process default unless one is installed, so a client the job builds
    /// over the defaults, `reqwest` included, offers the family's key
    /// exchange order.
    pub fn run<C, I, T, D, F>(self, args: I, dispatch: D) -> ExitCode
    where
        C: Parser,
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
        D: FnOnce(C) -> F,
        F: Future<Output = Result<ExitCode, Failure>>,
    {
        self.run_to(C::try_parse_from(args), dispatch, &mut io::stderr())
    }

    /// [`Run::run`] over the parse of its command line, with the failure
    /// line written to `stderr`.
    fn run_to<C, D, F>(
        self,
        parsed: Result<C, clap::Error>,
        dispatch: D,
        stderr: &mut dyn Write,
    ) -> ExitCode
    where
        D: FnOnce(C) -> F,
        F: Future<Output = Result<ExitCode, Failure>>,
    {
        let parsed = match parsed {
            Ok(parsed) => parsed,
            Err(error) => return usage(&error),
        };
        // NOTE: RFC 8446 §4.2.7; rustls's default offers P-384 before X25519, and a peer
        // that follows the client's order takes the first; a rustls 0.23.49 server ranks its own.
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            // An `Err` means another caller installed one first, which serves.
            drop(rustls::crypto::CryptoProvider::install_default(
                std::sync::Arc::unwrap_or_clone(crate::tls::provider()),
            ));
        }
        let runtime = match self.runtime() {
            Ok(runtime) => runtime,
            Err(error) => {
                let failure = Failure::from(error).with_context("cannot start the runtime");
                return self.report(&failure, stderr);
            }
        };
        match runtime.block_on(dispatch(parsed)) {
            Ok(code) => code,
            Err(failure) => self.report(&failure, stderr),
        }
    }

    /// The multi-threaded runtime with every driver on.
    fn runtime(self) -> io::Result<tokio::runtime::Runtime> {
        let mut builder = tokio::runtime::Builder::new_multi_thread();
        builder.enable_all();
        if let Some(bytes) = self.thread_stack_size {
            builder.thread_stack_size(bytes);
        }
        builder.build()
    }

    /// Writes `failure` to `stderr` and returns its exit code.
    fn report(self, failure: &Failure, stderr: &mut dyn Write) -> ExitCode {
        let code = ExitCode::from(failure.code.get());
        // NOTE: no specification governs this: our own design; a standard
        // error that refuses the line leaves the exit code as the report.
        match writeln!(stderr, "{}: {failure}", self.name) {
            Ok(()) | Err(_) => code,
        }
    }
}

/// Prints clap's answer to a command line it did not run and returns its
/// exit code: 0 for help and the version, clap's usage code otherwise.
fn usage(error: &clap::Error) -> ExitCode {
    let code = error.exit_code();
    if error.print().is_err() {
        return ExitCode::FAILURE;
    }
    u8::try_from(code).map_or(ExitCode::FAILURE, ExitCode::from)
}

/// A job that failed: its error, the line that says what was being done,
/// and the exit code.
///
/// Any [`Error`] converts into one with `?` and exits 1. Neither the
/// rendering nor the `Debug` form reads anything of the error but the
/// `Display` of each cause in its chain.
pub struct Failure {
    error: Box<dyn Error>,
    context: Option<String>,
    code: NonZeroU8,
}

impl<E: Error + 'static> From<E> for Failure {
    fn from(error: E) -> Self {
        Self::boxed(error)
    }
}

impl Failure {
    /// A failure over an error already boxed, such as an `anyhow::Error`
    /// or a message.
    #[must_use]
    pub fn boxed(error: impl Into<Box<dyn Error>>) -> Self {
        Self {
            error: error.into(),
            context: None,
            code: EXIT_FAILURE,
        }
    }

    /// A configuration the binary refuses to start on: the line opens with
    /// `cannot start` and the process exits [`EXIT_CONFIG`].
    ///
    /// `error` is any [`Error`] or an error already boxed, such as an
    /// `anyhow::Error`.
    #[must_use]
    pub fn refused_configuration(error: impl Into<Box<dyn Error>>) -> Self {
        Self::boxed(error)
            .with_context("cannot start")
            .with_code(EXIT_CONFIG)
    }

    /// A probe, such as `healthcheck`, that finds no server to ask: the line
    /// opens with `not up` and the process exits 1, which an orchestrator
    /// reads as a server not ready rather than a bad configuration.
    #[must_use]
    pub fn not_up(error: impl Into<Box<dyn Error>>) -> Self {
        Self::boxed(error).with_context("not up")
    }

    /// Opens the rendered line with `context`, such as `cannot start`.
    #[must_use]
    pub fn with_context(mut self, context: impl Into<String>) -> Self {
        self.context = Some(context.into());
        self
    }

    /// Exits with `code` in the place of 1, such as [`EXIT_CONFIG`].
    #[must_use]
    pub const fn with_code(mut self, code: NonZeroU8) -> Self {
        self.code = code;
        self
    }

    /// The exit code the failure ends the process with.
    #[must_use]
    pub const fn code(&self) -> NonZeroU8 {
        self.code
    }

    /// The error the failure carries.
    #[must_use]
    pub fn error(&self) -> &(dyn Error + 'static) {
        self.error.as_ref()
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(context) = &self.context {
            write!(f, "{context}: ")?;
        }
        f.write_str(&chain(self.error.as_ref()))
    }
}

impl fmt::Debug for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Failure")
            .field("error", &chain(self.error.as_ref()))
            .field("context", &self.context)
            .field("code", &self.code)
            .finish()
    }
}

/// The `config check` job: the running tree of `loaded` on standard output.
///
/// Every secret is redacted and each key is followed by where it came from
/// (`ferrohealth_config::report::check_report`); the job returns exit 0.
///
/// A product whose check goes further, such as resolving the tree or building
/// its clients, runs those steps beside this one and refuses with
/// [`Failure::refused_configuration`].
///
/// # Errors
///
/// Returns a [`Failure`] exiting [`EXIT_CONFIG`] when the tree does not
/// render as a TOML table, and one exiting 1 when standard output refuses the
/// report.
pub fn config_check<T: Serialize>(loaded: &Loaded<T>) -> Result<ExitCode, Failure> {
    config_check_to(loaded, &mut io::stdout().lock())
}

/// [`config_check`] with the report written to `out`.
fn config_check_to<T: Serialize>(
    loaded: &Loaded<T>,
    out: &mut dyn Write,
) -> Result<ExitCode, Failure> {
    let report = check_report(loaded).map_err(|error| {
        Failure::from(error)
            .with_context("cannot render the configuration")
            .with_code(EXIT_CONFIG)
    })?;
    writeln!(out, "{report}")
        .map_err(|error| Failure::from(error).with_context("cannot write the report"))?;
    Ok(ExitCode::SUCCESS)
}

/// Renders `error` and every cause behind it on one line, each separated
/// by `: `.
///
/// Each cause is read through its `Display` alone, so a type that redacts
/// itself there stays redacted.
#[must_use]
pub fn chain(error: &dyn Error) -> String {
    let mut line = error.to_string();
    let mut cause = error.source();
    while let Some(source) = cause {
        // NOTE: no specification governs this: our own design; writing to a
        // String cannot fail, so the result carries nothing.
        if write!(line, ": {source}").is_err() {
            break;
        }
        cause = source.source();
    }
    line
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::fmt;
    use std::process::ExitCode;

    use clap::{Parser, Subcommand};

    use super::{EXIT_CONFIG, EXIT_FAILURE, Failure, Run, chain, config_check_to};

    #[derive(Debug, Parser)]
    #[command(name = "ferrosys", version = "1.2.3")]
    struct Cli {
        #[command(subcommand)]
        command: Command,
    }

    #[derive(Debug, Subcommand)]
    enum Command {
        Ok,
        Fail,
        Async,
    }

    /// A cause whose `Debug` holds what its `Display` keeps out.
    struct Refused {
        secret: &'static str,
        source: Option<Box<Refused>>,
    }

    impl fmt::Debug for Refused {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "Refused({})", self.secret)
        }
    }

    impl fmt::Display for Refused {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            if self.source.is_some() {
                f.write_str("the token endpoint refused the client")
            } else {
                f.write_str("401 Unauthorized")
            }
        }
    }

    impl Error for Refused {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            let source: &(dyn Error + 'static) = self.source.as_deref()?;
            Some(source)
        }
    }

    fn refused() -> Refused {
        Refused {
            secret: "s3cr3t-password",
            source: Some(Box::new(Refused {
                secret: "s3cr3t-body",
                source: None,
            })),
        }
    }

    fn run(args: &[&str]) -> (ExitCode, String) {
        let mut stderr = Vec::new();
        let code = Run::new("ferrosys").run_to(
            Cli::try_parse_from(args.iter().copied()),
            |cli: Cli| async move {
                match cli.command {
                    Command::Ok => Ok(ExitCode::from(3)),
                    Command::Fail => Err(Failure::from(refused())
                        .with_context("cannot start")
                        .with_code(EXIT_CONFIG)),
                    Command::Async => {
                        let handle = tokio::spawn(async { 7_u8 });
                        handle.await.map(ExitCode::from).map_err(Failure::from)
                    }
                }
            },
            &mut stderr,
        );
        (code, String::from_utf8(stderr).expect("the line is UTF-8"))
    }

    #[test]
    fn a_usage_error_exits_with_clap_s_code_and_help_with_0() {
        let (code, stderr) = run(&["ferrosys", "unknown"]);
        assert_eq!(ExitCode::from(2), code, "clap's usage code");
        assert!(stderr.is_empty(), "clap writes its own refusal: {stderr}");
        assert_eq!(ExitCode::from(2), run(&["ferrosys"]).0, "a job is required");
        for asked in ["--help", "--version"] {
            assert_eq!(ExitCode::SUCCESS, run(&["ferrosys", asked]).0, "{asked}");
        }
    }

    #[test]
    fn the_dispatch_s_code_is_the_process_s() {
        assert_eq!((ExitCode::from(3), String::new()), run(&["ferrosys", "ok"]));
    }

    #[test]
    fn the_dispatch_runs_on_a_multi_threaded_runtime() {
        assert_eq!(ExitCode::from(7), run(&["ferrosys", "async"]).0);
        let stacked = Run::new("ferrosys").thread_stack_size(4 * 1024 * 1024).run(
            ["ferrosys", "async"],
            |_: Cli| async {
                let handle = tokio::task::spawn_blocking(|| 9_u8);
                handle.await.map(ExitCode::from).map_err(Failure::from)
            },
        );
        assert_eq!(ExitCode::from(9), stacked);
    }

    #[test]
    fn a_failure_prints_every_cause_and_exits_with_its_code() {
        let (code, stderr) = run(&["ferrosys", "fail"]);
        assert_eq!(ExitCode::from(78), code, "EX_CONFIG");
        assert_eq!(
            "ferrosys: cannot start: the token endpoint refused the client: 401 Unauthorized\n",
            stderr
        );
    }

    #[test]
    fn nothing_past_each_cause_s_display_is_rendered() {
        let failure = Failure::from(refused());
        for rendered in [
            failure.to_string(),
            format!("{failure:?}"),
            chain(&refused()),
        ] {
            assert!(!rendered.contains("s3cr3t"), "{rendered}");
            assert!(rendered.contains("401 Unauthorized"), "{rendered}");
        }
        assert_eq!(1, failure.code().get(), "a failure exits 1 unless named");
    }

    #[test]
    fn a_boxed_error_keeps_its_chain() {
        let message = Failure::boxed("the listener is taken").with_context("cannot serve");
        assert_eq!("cannot serve: the listener is taken", message.to_string());
        let boxed: Box<dyn Error> = Box::new(refused());
        assert_eq!(
            "the token endpoint refused the client: 401 Unauthorized",
            Failure::boxed(boxed).to_string()
        );
        assert_eq!(
            "401 Unauthorized",
            Failure::boxed(boxed_root()).error().to_string()
        );
    }

    fn boxed_root() -> Box<dyn Error> {
        Box::new(Refused {
            secret: "s3cr3t",
            source: None,
        })
    }

    #[test]
    fn a_refused_configuration_exits_78_and_a_probe_not_up_exits_1() {
        let refused = Failure::refused_configuration(refused());
        assert_eq!(EXIT_CONFIG, refused.code());
        assert_eq!(
            "cannot start: the token endpoint refused the client: 401 Unauthorized",
            refused.to_string()
        );
        let probe = Failure::not_up(boxed_root());
        assert_eq!(EXIT_FAILURE, probe.code());
        assert_eq!("not up: 401 Unauthorized", probe.to_string());
    }

    #[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Settings {
        user: String,
        password: Option<ferrohealth_secret::secret::Secret>,
    }

    fn loaded(file: &str) -> ferrohealth_config::loader::Loaded<Settings> {
        ferrohealth_config::loader::Loader::new("FERROSYS")
            .expect("the prefix is valid")
            .load_sources(Some(file), None, &std::collections::BTreeMap::new())
            .expect("the file loads")
    }

    #[test]
    fn config_check_writes_the_redacted_tree_and_exits_0() {
        let mut out = Vec::new();
        let code = config_check_to(
            &loaded("user = \"ferrosys\"\npassword = \"Qz7sentinel\"\n"),
            &mut out,
        )
        .expect("the tree renders");
        assert_eq!(ExitCode::SUCCESS, code);
        let report = String::from_utf8(out).expect("the report is UTF-8");
        assert!(report.contains("user = \"ferrosys\"  # file"), "{report}");
        assert!(report.contains("password = \"***\"  # file"), "{report}");
        assert!(!report.contains("Qz7sentinel"), "{report}");
        assert!(report.ends_with('\n'), "one line ends the report");
    }

    /// A standard output that refuses every write.
    struct Closed;

    impl std::io::Write for Closed {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn config_check_refuses_a_closed_output_with_exit_1() {
        let failure = config_check_to(&loaded("user = \"ferrosys\"\n"), &mut Closed)
            .expect_err("the output is closed");
        assert_eq!(EXIT_FAILURE, failure.code());
        assert!(
            failure.to_string().starts_with("cannot write the report: "),
            "{failure}"
        );
    }

    /// A tree that loads and refuses to serialize.
    #[derive(Debug, Default, serde::Deserialize)]
    #[serde(default)]
    struct Unrenderable {
        user: String,
    }

    impl serde::Serialize for Unrenderable {
        fn serialize<S: serde::Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("refused"))
        }
    }

    #[test]
    fn config_check_refuses_a_tree_that_does_not_render_with_exit_78() {
        let loaded = ferrohealth_config::loader::Loader::new("FERROSYS")
            .expect("the prefix is valid")
            .load_sources::<Unrenderable>(
                Some("user = \"ferrosys\"\n"),
                None,
                &std::collections::BTreeMap::new(),
            )
            .expect("the file loads");
        assert_eq!("ferrosys", loaded.settings().user);
        let mut out = Vec::new();
        let failure = config_check_to(&loaded, &mut out).expect_err("the tree does not render");
        assert_eq!(EXIT_CONFIG, failure.code());
        assert!(
            failure
                .to_string()
                .starts_with("cannot render the configuration: "),
            "{failure}"
        );
        assert!(out.is_empty(), "nothing is written");
    }
}
