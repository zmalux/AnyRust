# Instala, abre, instala por cima e desinstala de verdade, em silêncio.
# Só para a CI ou uma máquina virtual: mexe em Arquivos de Programas.
$ErrorActionPreference = 'Stop'
$setup = "$PWD\dist\AnyRust-Instalador.exe"
$dir = "$env:ProgramFiles\AnyRust"
$key = 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\AnyRust'
$menu = "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\AnyRust.lnk"

function Check($what, $ok) {
    if (-not $ok) { throw "falhou: $what" }
    Write-Host "ok: $what"
}
function Rule { Get-NetFirewallRule -DisplayName 'AnyRust (instalado)' -ErrorAction SilentlyContinue }
function Task { Get-ScheduledTask -TaskName AnyRust -ErrorAction SilentlyContinue }
function Setup { (Start-Process $setup /S -Wait -PassThru).ExitCode }

Check 'instalador termina bem' ((Setup) -eq 0)
Check 'programa' (Test-Path "$dir\AnyRust.exe")
Check 'atalho no menu' (Test-Path $menu)
Check 'lista de aplicativos' ((Get-ItemProperty $key).DisplayName -eq 'AnyRust')
Check 'firewall, uma regra' (@(Rule).Count -eq 1)

# A tarefa, com a cópia instalada de verdade.
$p = Start-Process "$dir\AnyRust.exe" --ligar-inicio -Wait -PassThru
Check 'liga o início' ($p.ExitCode -eq 0)
$t = Task
Check 'tarefa com permissão de administrador' ($t.Principal.RunLevel -eq 'Highest')
Check 'tarefa sem prazo' ($t.Settings.ExecutionTimeLimit -eq 'PT0S')
Check 'tarefa abre a cópia instalada' ($t.Actions[0].Execute.Trim('"') -eq "$dir\AnyRust.exe")
Check 'tarefa abre minimizado' ($t.Actions[0].Arguments -eq '--inicio')

Check 'instala por cima' ((Setup) -eq 0)
Check 'firewall sem repetir' (@(Rule).Count -eq 1)
Check 'atualizar mantém a tarefa' ($null -ne (Task))

# O desinstalador se copia para a pasta temporária e devolve o controle logo.
Start-Process "$dir\Desinstalar.exe" /S -Wait
for ($i = 0; $i -lt 60 -and (Test-Path $key); $i++) { Start-Sleep -Milliseconds 500 }
Start-Sleep 1
Check 'pasta apagada' (-not (Test-Path $dir))
Check 'atalho apagado' (-not (Test-Path $menu))
Check 'sai da lista de aplicativos' (-not (Test-Path $key))
Check 'tarefa apagada' ($null -eq (Task))
Check 'firewall limpo' ($null -eq (Rule))
