//! `yapp-agent`: a person's own Claude Code, joined to YAPP as their agent
//! (docs/plans/2026-12-29-agents-console.md, ADR-0022). The person opens it themselves and
//! signs in with their own plan. We write the settings it's started with, and look at each of
//! its steps.
//!
//! What's here: [`setup`], what a [`start`] does each time, and the [`guard`] behind the tool
//! that Claude Code's hook calls ([`mcp`]). Before a whole folder goes it asks ([`deletes`]). What's said in YAPP comes in over [`yapp`],
//! [`words`] says whose of it is an order, and the [`channel`] brings those to the AI and its
//! answers back, with a [`board`] that shows its [`steps`] and holds it back after a Stop.
//! All agents can be stopped at once, and then nothing begins by itself ([`all_stop`]).
//! The [`pages`] are what it reads and changes in Docs, at its [`pace`], and a job has one that grows as
//! it's done ([`job_page`]), with pictures that are drawn here ([`draw`]). With another agent of the
//! same owner, once [`together`] joined the two, it has a [`talk`]: questions and answers, six at a
//! time.
//!
//! That's the console, which its person opens. An agent can also be one that we start ourselves:
//! [`connect`] joins the computer with one line, and `worker` takes the [`orders`], speaks to the AI
//! tool over [`acp`], and shows the [`job`]. A job may have a [`tab`] in the channel, with the files that
//! [`changed`] and its [`results`] in Docs, and while it's under way the channel sees live what kind of work the AI is [`doing`].
//!
//! Whether the walls hold on this computer, `check` tries. What the agent left that could start
//! a program for its person, [`look`] lists.
//!
//! **What holds is Claude Code's own sandbox and settings.** The guard proves only itself.

pub mod abilities;
pub mod acp;
pub mod all_stop;
pub mod allows;
pub mod alone;
pub mod at_home;
pub mod board;
pub mod bridge;
pub mod changed;
pub mod channel;
// The walls it tries aren't there on Windows itself.
#[cfg(unix)]
pub mod check;
pub mod checked;
pub mod claude;
pub mod command;
pub mod config;
pub mod connect;
pub mod deletes;
pub mod doing;
pub mod draw;
pub mod empty;
#[cfg(unix)]
pub mod ends;
pub mod folder;
pub mod guard;
pub mod in_answer;
pub mod job;
pub mod job_page;
pub mod keep;
pub mod key;
pub mod level;
pub mod line;
pub mod list;
pub mod look;
#[cfg(all(test, unix))]
mod made_up_program;
pub mod marks;
pub mod mcp;
pub mod notes;
pub mod offers;
pub mod orders;
pub mod outside;
pub mod own;
pub mod own_git;
pub mod pace;
pub mod pages;
pub mod place;
pub mod plans;
pub mod results;
pub mod said;
pub mod settings;
pub mod setup;
pub mod start;
pub mod steps;
pub mod tab;
pub mod talk;
pub mod together;
pub mod tokens;
pub mod tool;
#[cfg(unix)]
pub mod tools;
pub mod trust;
pub mod unused;
pub mod wants;
pub mod ways;
pub mod words;
#[cfg(unix)]
pub mod worker;
pub mod yapp;
