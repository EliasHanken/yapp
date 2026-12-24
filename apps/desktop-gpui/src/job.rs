//! Work for the server: where it runs, and how it ends with what asked for it.

use std::any::Any;
use std::marker::PhantomData;
use std::ops::Deref;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::runtime::Handle;
use tokio::task::{AbortHandle, JoinError, JoinHandle};

/// The client's runtime, for the app's jobs.
///
/// Tokio makes its own code for running a task (5 to 10 KB on Windows) anew for every kind
/// of future it's given, and the app has over 300. So they all go to it as one kind, in a box
/// and with their answer in one, and that code is in the app once (docs/research/app-size.md).
#[derive(Clone, Debug)]
pub(crate) struct Jobs(Handle);

/// Any job, as tokio gets it.
type Boxed = Pin<Box<dyn Future<Output = Box<dyn Any + Send>> + Send>>;

impl Jobs {
    pub(crate) fn on(runtime: &Handle) -> Self {
        Jobs(runtime.clone())
    }

    /// Runs `job` to its end, unless what this gives back is told to stop it.
    pub(crate) fn spawn<T: Send + 'static>(
        &self,
        job: impl Future<Output = T> + Send + 'static,
    ) -> Answer<T> {
        let job: Boxed = Box::pin(async move { Box::new(job.await) as Box<dyn Any + Send> });
        Answer {
            job: self.0.spawn(job),
            of: PhantomData,
        }
    }
}

/// All else is as tokio has it.
impl Deref for Jobs {
    type Target = Handle;

    fn deref(&self) -> &Handle {
        &self.0
    }
}

/// What a job ends with, once it has: tokio's [`JoinHandle`] for [`Jobs::spawn`]. Dropping it
/// leaves the job running.
pub(crate) struct Answer<T> {
    job: JoinHandle<Box<dyn Any + Send>>,
    of: PhantomData<fn() -> T>,
}

impl<T> Answer<T> {
    pub(crate) fn abort_handle(&self) -> AbortHandle {
        self.job.abort_handle()
    }
}

impl<T: 'static> Future for Answer<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let answer = Pin::new(&mut self.job).poll(cx);
        answer.map_ok(|answer| *answer.downcast().expect("boxed as a T by `spawn`"))
    }
}

/// A job on the client's runtime, stopped when this is dropped.
pub(crate) struct Job(pub(crate) AbortHandle);

impl Drop for Job {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_gives_its_own_answer_and_says_when_it_was_stopped_or_broke() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let jobs = Jobs::on(rt.handle());
        let said = jobs.spawn(async { Ok::<_, String>(vec![1, 2]) });
        assert_eq!(rt.block_on(said).unwrap(), Ok(vec![1, 2]));
        let stopped = jobs.spawn(std::future::pending::<u8>());
        stopped.abort_handle().abort();
        assert!(rt.block_on(stopped).unwrap_err().is_cancelled());
        let broke = jobs.spawn(async { panic!("on purpose") as u8 });
        assert!(rt.block_on(broke).unwrap_err().is_panic());
    }

    /// What's asked for once and never looked at again still gets done.
    #[test]
    fn a_job_goes_on_when_nobody_waits_for_it() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (tell, told) = tokio::sync::oneshot::channel();
        drop(Jobs::on(rt.handle()).spawn(async move { tell.send(7) }));
        assert_eq!(rt.block_on(told), Ok(7));
    }
}
