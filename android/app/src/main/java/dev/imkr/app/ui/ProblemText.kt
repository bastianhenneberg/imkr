package dev.imkr.app.ui

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import dev.imkr.app.R
import dev.imkr.app.core.Problem

/** [problem] in words for the person holding the phone. */
@Composable
fun problemText(problem: Problem): String =
    when (problem) {
        Problem.NotPaired -> {
            stringResource(R.string.problem_not_paired)
        }

        is Problem.WrongCode -> {
            stringResource(R.string.problem_wrong_code, problem.detail)
        }

        // The machine's own words: what to name the phone instead.
        is Problem.NameRefused -> {
            problem.detail
        }

        is Problem.NotInVpn -> {
            stringResource(R.string.problem_not_in_vpn, problem.host)
        }

        is Problem.WrongCertificate -> {
            stringResource(R.string.problem_wrong_certificate, problem.host)
        }

        is Problem.Unreachable -> {
            stringResource(R.string.problem_unreachable, problem.host, problem.port, problem.reason)
        }

        is Problem.Server -> {
            stringResource(R.string.problem_server, problem.detail, problem.status)
        }

        // The core's own words: what to do with the recording.
        is Problem.Recording -> {
            problem.detail
        }

        Problem.TooOld -> {
            stringResource(R.string.problem_too_old)
        }

        is Problem.Internal -> {
            stringResource(R.string.problem_internal, problem.detail)
        }
    }
