<p align="center">
  <img src="crates/app/assets/icon.svg" width="112" alt="">
</p>
<h1 align="center">AnyRust</h1>
<p align="center">
  Acesso remoto entre PC e celular, nos dois sentidos, escrito em Rust.<br>
  Conexão direta, atraso baixo e criptografia de ponta a ponta.
</p>

<p align="center">
  <img src="docs/sessao.png" width="820" alt="Um computador controlando outro pelo AnyRust, com o atraso da imagem na barra de cima">
</p>

## O que ele faz

| De | Para | Como fica |
|---|---|---|
| PC | PC | Mouse, teclado com acentos, atalhos, vários monitores, copiar e colar, envio de arquivos |
| Celular | PC | Trackpad ou toque direto, pinça para ampliar, rolagem com dois dedos, barra com Esc, Ctrl, Alt, Win, setas e F1 a F12 |
| PC | Celular | Clique vira toque, arrastar vira deslizar, a roda rola a tela, e há botões de Voltar, Início e Recentes |
| Celular | Celular | O toque passa direto, com toque longo |

Feito para **Windows 10 e 11**, **Android 8 ou mais novo** e **Linux com X11**.

| Sistema | O que já foi testado |
|---|---|
| Linux (X11) | Sessão completa entre duas telas: imagem, mouse, teclado com acentos |
| Windows | Imagem, clique e teclado com acentos no Wine; falta testar em um Windows de verdade |
| Android | Nos dois sentidos, no emulador com Android 11: imagem, toque, rolagem, teclado com acentos e botões; falta testar em um celular de verdade |

## Como usar

1. Abra o AnyRust nos dois aparelhos.
2. No que vai controlar, digite o **ID** e a **senha** que aparecem no outro.
3. Toque em **Conectar**.

Na mesma rede, o ID basta: um aparelho acha o outro sozinho. Também dá para
digitar o endereço IP. Para acessar pela internet, veja
[Servidor](#servidor-para-acessar-de-fora).

Para controlar um **celular**, ele precisa de duas autorizações, na tela inicial
do app: compartilhar a tela e ativar o AnyRust em Acessibilidade. O Android não
deixa nenhum aplicativo pular essa etapa. Em alguns aparelhos, um APK instalado
por fora da loja só pode ativar a Acessibilidade depois de abrir as informações
do app, tocar nos três pontos e escolher **Permitir configurações restritas**.

### Gestos no celular controlando um PC

<img src="docs/toque.png" width="820" alt="Interface de toque, com a barra de teclas embaixo da imagem">

| Gesto | Trackpad | Toque direto |
|---|---|---|
| Um dedo | Move o cursor | Arrasta |
| Toque | Clica onde está o cursor | Clica onde tocou |
| Segurar | Segura o botão, para arrastar | Botão direito |
| Toque com dois dedos | Botão direito | Botão direito |
| Toque com três dedos | Botão do meio | Botão do meio |
| Dois dedos deslizando | Rola | Rola, ou passeia pela imagem ampliada |
| Pinça | Amplia | Amplia |

## Por que o atraso é baixo

- **Caminho mais curto.** Os aparelhos se conectam direto, por QUIC sobre UDP. O
  servidor só entra se a rede impedir.
- **Nada de fila.** Poucos quadros viajam ao mesmo tempo. Se a rede aperta, o app
  pula para a imagem mais nova e reduz a taxa antes que o atraso apareça.
- **Movimento sem espera.** A posição do mouse vai em pacotes avulsos. Um pacote
  perdido não segura os seguintes.
- **Cursor local.** O ponteiro se move na hora, sem esperar a imagem voltar.
- **Android sem cópias.** A tela vai da GPU direto para o codificador do celular,
  e o Wi-Fi sai do modo de economia durante o uso.

Do clique até a imagem mudar, em 1080p, com a sessão inteira no caminho e a rede
simulada numa máquina Linux de 4 núcleos:

| Rede | Metade das vezes, até | 95% das vezes, até |
|---|---|---|
| Sem atraso | 29 ms | 35 ms |
| Ping de 20 ms | 47 ms | 54 ms |
| Ping de 20 ms, 2% de perda | 48 ms | 89 ms |
| Ping de 80 ms, 1% de perda | 110 ms | 236 ms |

A conta não inclui o tempo do monitor nem da captura real da tela. Para repetir:

```sh
cargo run --release -p anyrust-core --example latency -- 10 2   # ida em ms, perda em %
```

## Segurança

- A senha nunca trafega. Ela é conferida com SPAKE2, amarrado à conexão TLS 1.3,
  o que impede testar senhas offline e denuncia um intermediário.
- O ID é calculado do certificado do aparelho. Quando você conecta por ID, o app
  confere se quem respondeu é mesmo o dono dele.
- O servidor vê IDs e endereços IP. Não vê a tela, a senha nem o que é digitado.
- Depois de 5 senhas erradas há uma pausa de 30 segundos, e a senha temporária é
  trocada.
- Quem está sendo acessado sempre vê o aviso, com o botão **Encerrar**. Dá para
  exigir aprovação a cada conexão.

A senha fixa, se você criar uma, fica guardada no próprio aparelho, em um arquivo
da sua conta de usuário. Os detalhes estão em [docs/arquitetura.md](docs/arquitetura.md).

> Use só em aparelhos seus ou com autorização do dono. Desconfie de quem ligar
> pedindo seu ID e sua senha.

## Servidor, para acessar de fora

Pela internet, os aparelhos precisam de um ponto de encontro com IP público. Ele
é leve, e uma VPS pequena basta:

```sh
anyrust-server            # portas UDP 21710 e 21711
```

Libere as duas portas UDP no firewall e coloque o endereço em **Configurações**,
nos dois aparelhos. Com Docker:

```sh
docker build -t anyrust-server .
docker run -d --restart unless-stopped -p 21710-21711:21710-21711/udp -v anyrust:/data anyrust-server
```

## Compilar

```sh
cargo build --release -p anyrust-app       # aplicativo de computador
cargo build --release -p anyrust-server    # servidor
cargo test --workspace
```

É preciso Rust 1.95 ou mais novo e um compilador C++. No Linux, instale também
`libxkbcommon-dev`. Para o APK, defina `ANDROID_HOME` e rode
`scripts/build-apk.sh`.

```
crates/core      protocolo, rede, criptografia, vídeo e gestos
crates/app       interface (egui) e a parte de cada sistema
crates/server    ponto de encontro e relay
android          manifesto e a camada fina em Java que o Android exige
```

## O que ainda não tem

- Som
- Compartilhar a tela de Linux com Wayland, e versões para macOS e iPhone
- Formato do cursor remoto (a seta não vira mãozinha nem barra de texto)
- Codificação de vídeo pela placa de vídeo no computador; hoje é pelo processador
- Controlar janelas abertas como administrador no Windows, a menos que o AnyRust
  também seja aberto como administrador

## Licença

[MIT](LICENSE). O vídeo usa o [OpenH264](https://github.com/cisco/openh264), da
Cisco, sob licença BSD. O H.264 é coberto por patentes em alguns países, o que
pode exigir licença para uso comercial.

AnyRust é um projeto independente, sem ligação com a AnyDesk.
