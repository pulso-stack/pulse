# PSScriptAnalyzer rules used in CI.
@{
    Severity     = @('Error', 'Warning')
    ExcludeRules = @(
        # The scripts print messages for whoever is watching the window: Write-Host is intentional.
        'PSAvoidUsingWriteHost',
        # Internal script functions, not public cmdlets: -WhatIf/-Confirm make no sense here.
        'PSUseShouldProcessForStateChangingFunctions',
        # An empty "catch { }" is used on purpose where the failure does not matter (e.g. the client disconnected).
        'PSAvoidUsingEmptyCatchBlock',
        # Internal helpers that return several items have plural names (e.g. Get-Phones) on purpose.
        'PSUseSingularNouns'
    )
}
