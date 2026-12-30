# Arquitetura

## Conexão

```
 quem controla                 servidor                 quem compartilha
      │  registro (QUIC) ─────────▶│◀──────── registro (QUIC)  │
      │  "quero falar com ID X" ──▶│── "ID Y quer falar" ─────▶│
      │◀── endereços + passe ──────│                           │
      │◀═══════════ QUIC direto, todos os endereços ══════════▶│
      │◀─ ─ ─ ─ relay, se nada abrir em 1,2 s ─ ─ ─ ─ ─ ─ ─ ─ ▶│
```

Um único socket UDP recebe conexões, faz conexões e fala com o servidor. Assim o
endereço que o servidor enxerga é o mesmo que o outro lado precisa usar, e é
possível abrir passagem no NAT: os dois lados mandam pacotes ao mesmo tempo.

Em paralelo, a busca na rede local pergunta por broadcast (UDP 21701) quem tem o
ID. O primeiro caminho que funcionar vence.

O relay copia pacotes UDP entre dois endereços que apresentaram o mesmo passe de
128 bits. O QUIC continua de ponta a ponta, por dentro dele.

## Autenticação

1. TLS 1.3 com certificado dos dois lados. Cada um prova ter a própria chave.
2. O ID (10 dígitos) é um resumo SHA-256 do certificado. Conectando por ID, o app
   recalcula e compara.
3. Quem acessa entra de um destes jeitos:
   - **Pedido.** A pessoa do outro lado aceita na tela e escolhe as permissões.
   - **Senha.** SPAKE2 gera uma chave comum, e cada lado envia um HMAC dela sobre
     um valor exportado da sessão TLS.
   - **Entrada automática.** O aparelho acessado guardou o SHA-256 do certificado
     de quem já entrou com a senha e marcou essa opção. Vale enquanto a senha não
     mudar e a aprovação manual estiver desligada.
   - **Retomada.** Se a rede cair, um segredo da sessão vale por 90 segundos.

O ID tem cerca de 33 bits, e alguém com recursos conseguiria gerar um certificado
com o mesmo ID. Com senha isso não adianta: a confirmação falha, dos dois lados.
Num ataque de intermediário há duas sessões TLS, com valores exportados
diferentes, e ela também falha. No pedido sem senha, a primeira conexão confia no
ID e na pessoa que aceita. Depois dela, quem acessa guarda o certificado inteiro
do outro e recusa um diferente.

## Permissões

Controle, área de transferência e arquivos são conferidos no aparelho acessado, a
cada mensagem. Mudar uma permissão no meio da sessão vale na hora e solta as teclas
que estiverem apertadas.

## Proteção do processo (`harden.rs`)

Aplicada no começo do `main`, antes das threads:

- **Windows:** `ProcessChildProcessPolicy` (sem processos filhos), sem pontos de
  extensão antigos, sem imagens remotas, e DLLs só da pasta do sistema.
- **Linux:** filtro seccomp que nega `execve` e `execveat`.
- **Android:** vale o isolamento do próprio sistema. O app não executa comandos.

## Canais

| Canal | Conteúdo | Por quê |
|---|---|---|
| Stream de controle | Qualidade, monitor, área de transferência | Ordem e entrega garantidas |
| Stream de entrada, prioridade alta | Cliques, teclas, texto | Nada pode se perder |
| Datagramas | Posição do mouse, confirmação de quadros | Só o mais novo interessa |
| Um stream por quadro | Vídeo H.264 | Uma perda atrasa só aquele quadro |
| Um stream por arquivo, prioridade baixa | Arquivos | Cede a vez ao resto |

Cliques levam a posição e um número de sequência. Um movimento atrasado que chega
depois do clique é descartado.

## Controle de atraso (`flow.rs`)

- **Janela.** Ficam a caminho no máximo os quadros que cabem no tempo de ida e
  volta, mais um. Com a janela cheia, nada é codificado.
- **Taxa.** O tempo de entrega de cada quadro é comparado com o menor dos últimos
  10 segundos. A diferença é fila. Fila acima de 30 ms reduz a taxa em 25%; sem
  fila e com a banda em uso, ela sobe 6% a cada 200 ms.

## Vídeo

No computador, a captura usa DXGI Desktop Duplication (com GDI de reserva) ou X11,
e a codificação é feita pelo OpenH264 em fatias paralelas. Quando a tela para, seis
quadros extras refinam a imagem e o envio cessa.

O OpenH264 fica no modo "câmera". O modo "tela" estourou a taxa pedida em mais de
4 vezes e levou o dobro do tempo no conteúdo de `examples/bench.rs`.

No Android, o `MediaProjection` desenha direto na superfície de entrada do
`MediaCodec`.

## Por que há Java no projeto

O Android só aceita como `Service`, `AccessibilityService` e `Activity` classes que
existam no DEX do app. Elas estão em `android/java`, e se limitam a receber
chamadas do Rust e repassar avisos do sistema.
