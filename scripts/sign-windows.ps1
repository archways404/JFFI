# Run on a Windows x64 packaging runner. Only the staged copies are signed.
param(
    [Parameter(Mandatory = $true)][string]$Application,
    [Parameter(Mandatory = $true)][string]$Engine
)
$ErrorActionPreference = 'Stop'
$kit = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Windows Kits\10\bin'
$tool = Get-ChildItem -Path "$kit\*\x64\signtool.exe" -File |
    Sort-Object -Property { [version]$_.Directory.Parent.Name } -Descending |
    Select-Object -First 1
if (!$tool) { throw 'Install Windows SDK signing tools.' }

# The PowerShell certificate provider cannot delete stores under CurrentUser.
Add-Type -TypeDefinition @'
using System.Runtime.InteropServices;
public static class JffiTemporaryStore {
    [DllImport("crypt32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    public static extern bool CertUnregisterSystemStore(string name, uint flags);
}
'@

# Use a private, per-run store. Never pass the PFX password to a child process.
$certificates = [System.Security.Cryptography.X509Certificates.X509Certificate2Collection]::new()
try {
    $certificates.Import([Convert]::FromBase64String($env:JFFI_WINDOWS_PFX_BASE64),
        $env:JFFI_WINDOWS_PFX_PASSWORD, [System.Security.Cryptography.X509Certificates.X509KeyStorageFlags]::UserKeySet)
} finally {
    $env:JFFI_WINDOWS_PFX_BASE64 = $null
    $env:JFFI_WINDOWS_PFX_PASSWORD = $null
}
$keys = @($certificates | Where-Object HasPrivateKey)
if ($keys.Count -ne 1) { throw 'Expected one private code signing key in the PFX.' }
$name = 'JFFI-' + [guid]::NewGuid().ToString('N')
$store = [System.Security.Cryptography.X509Certificates.X509Store]::new($name, 'CurrentUser')
$store.Open('ReadWrite')
try {
    $store.AddRange($certificates)
    $thumbprint = $keys[0].Thumbprint
    foreach ($file in @($Application, $Engine)) {
        & $tool.FullName sign /s $name /sha1 $thumbprint /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 $file
        if ($LASTEXITCODE) { throw 'Authenticode signing failed.' }
        & $tool.FullName verify /pa /all /tw $file
        if ($LASTEXITCODE) { throw 'Authenticode verification failed.' }
        $signature = Get-AuthenticodeSignature -LiteralPath $file
        if ($signature.Status -ne 'Valid' -or !$signature.TimeStamperCertificate -or
            $signature.SignerCertificate.Thumbprint -ne $thumbprint) {
            throw 'The verified signer or timestamp is missing.'
        }
    }
} finally {
    try {
        $store.RemoveRange($certificates)
    } finally {
        $store.Close()
        foreach ($cert in $certificates) { $cert.Dispose() }
        # CERT_SYSTEM_STORE_CURRENT_USER, without the flag to delete a nonempty store.
        if (![JffiTemporaryStore]::CertUnregisterSystemStore($name, 0x10000)) {
            throw [ComponentModel.Win32Exception]::new([Runtime.InteropServices.Marshal]::GetLastWin32Error())
        }
    }
}
