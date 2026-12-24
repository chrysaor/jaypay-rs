# 0231. Each agent has its own package

## Release

0.22.0 (unreleased)

## Status

accepted

## Context

The owner wants room for other agents alongside the knowledge agent. The offline search commands already have callers in CI and in the guides.

## Options

Keep one executable for every agent or give each agent a package in the existing workspace.

## Decision

Each agent owns a directory under `agent/agents/` with its package, source and tests. The workspace keeps one lockfile. Knowledge remains the default package for the two existing commands.

## What we gave up

A new agent needs its own command and CI coverage. The default knowledge checks do not exercise sibling packages.

## When to decide again

Review shared code when a second agent needs the same behavior.

## Links

- [#953](https://github.com/chrysaor/jaypay-rs/issues/953)
