# Antigravity verification recovery

A current local task ending with “Verification Required” marks its Cockpit
account as disabled with the reason `verification_required`. The account is
excluded from automatic switch candidates and task recovery until its disabled
state is cleared through the existing verification workflow.

The periodic scheduler checks this failure independently of quota exhaustion
and the quota-based auto-switch toggle. Switching still respects account
selection/exclusion rules. An interrupted main task's verification error
bypasses the activity check, so running subagents or background tasks do not
delay switching. Other switch conditions retain the normal activity check.
Switching can restart Antigravity and interrupt those workers. If no eligible replacement exists, the account remains
flagged and the notification stays visible.

Only unresolved terminal errors newer than the current account's last-use
timestamp are attributed to that account. Successful continuation supersedes
an earlier error. SSH task errors are not attributed to the local account
because remote machines may use independent account pools.

A banner at the top of Cockpit shows the affected account's name and email.
Dismissal is saved per account and verification incident. Dismissal does not
enable the account or clear its verification status. A later incident can
show a new banner.

Local regression coverage includes attribution after an account switch,
remaining quota, successful continuation, and persistent dismissal keys.

Before a local automatic account switch (including verification, disabled-account,
quota and credits triggers), Cockpit shows a 30-second countdown at the top of
all pages. **Cancel switch** keeps the current Antigravity login and pauses local
automatic switching for that login. Repeated verification errors and quota checks
cannot override this choice. The pause survives Cockpit restarts. It does not
clear the account's verification flag or dismiss the separate verification notice.
You can verify and continue in Antigravity while switching is paused.

Choose **Resume automatic switching** in the pause banner to allow future checks
again; a new countdown precedes a switch. Manually switching accounts also clears
the pause. Manual switches and independent remote-server policies are unchanged.
The backend owns the deadline and cancellation, and rechecks the selected login,
candidate eligibility, settings and activity before switching. The grace period
still applies when a verification error interrupts the main task while background
workers are running. Closing a page does not bypass the grace period; restarting
Cockpit starts a fresh countdown rather than restoring an expired deadline.
