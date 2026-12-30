# Instalar no celular

## Para controlar o PC pelo celular

Instale o `AnyRust.apk`. Ele não usa Acessibilidade. O Android ainda pode pedir
para permitir a instalação de fontes desconhecidas.

## Para o celular também ser controlado, por cabo USB

O `AnyRust-controle-total.apk` usa Acessibilidade. O Play Protect bloqueia esse
tipo de app quando o APK vem do navegador, de mensagens ou do gerenciador de
arquivos. Pelo cabo, a instalação usa a ferramenta oficial do Android.

1. No celular, abra **Configurações**, **Sobre o telefone**, e toque sete vezes em
   **Número da versão**. Em alguns modelos ele fica em **Informações do software**.
2. Em **Opções do desenvolvedor**, ligue a **Depuração USB**. Em aparelhos Xiaomi,
   ligue também **Instalar via USB**.
3. No PC, abra o PowerShell e instale a ferramenta do Google:

   ```powershell
   winget install Google.PlatformTools
   ```

4. Feche e abra o PowerShell. Ligue o celular pelo cabo e rode:

   ```powershell
   adb devices
   ```

   Aceite a pergunta na tela do celular. O aparelho deve aparecer como `device`.
5. Instale, trocando o caminho se a pasta for outra:

   ```powershell
   adb install -r "$env:USERPROFILE\Downloads\AnyRust\AnyRust-controle-total.apk"
   ```

6. No celular, abra o AnyRust e toque em **Abrir Acessibilidade** para ativá-lo.
7. Ao terminar, desligue a **Depuração USB**.

Se o Play Protect avisar mesmo assim, leia o aviso antes de decidir. Não é preciso
desligar o Play Protect.
