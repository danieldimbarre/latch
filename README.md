<p align="center"><img src="assets/latch-128.png" width="96" alt=""></p>

# Latch

Replay instantâneo para Windows que gasta o mínimo possível. O Latch fica na bandeja gravando os últimos minutos da tela e salva um clipe quando você aperta um atalho. Não há interface aberta: a janela de configurações é outro programa, desenhado na GPU, que some da memória ao fechar.

Escrito em Rust, sem FFmpeg e sem OBS por baixo. Ele fala direto com o Windows e com o driver de vídeo.

## O que ele faz

- Grava o monitor pela Desktop Duplication, com escala, cor e cursor resolvidos no motor de vídeo da placa. A parte 3D da GPU fica toda para o jogo.
- Codifica em AV1, HEVC ou H.264 (8 ou 10 bits) no codificador dedicado da placa.
- Testa o seu PC com um botão e sugere o melhor codec, a taxa de quadros e onde guardar o replay.
- Guarda o buffer **na memória**, **no disco** ou em modo **misto**, que usa a RAM que sobra e a devolve quando um jogo precisa.
- Grava faixas de áudio separadas: microfone, um aplicativo só (como o Discord) e o resto do desktop **sem** esse aplicativo.
- Salva um clipe em uma fração de segundo, porque o buffer já está no formato final. O vídeo não é reprocessado.
- Para de gravar com a tela bloqueada, desligada ou com o PC suspenso.

## Consumo

Medido com o desktop parado em 2560×1440 a 60 qps, em um Ryzen 5 PRO 4650G com Arc B580, junto com um OBS gravando o mesmo replay:

| | Latch | OBS |
|---|---|---|
| CPU (de um núcleo) | 5,6 % | 13,9 a 15,9 % |
| Memória residente, sem contar o buffer | 13 MB | 187 MB |
| Threads | 26 | 89 |

O código do próprio Latch responde por cerca de 1 % desse tempo de CPU. A maior parte é o driver de vídeo preparando cada quadro. O caminho até esses números, com as ideias testadas e as descartadas, está em [docs/decisoes.md](docs/decisoes.md).

## Requisitos

- Windows 11, ou Windows 10 versão 2004 ou mais nova
- Uma placa de vídeo com codificador de vídeo

| Placa | Caminho | Situação |
|---|---|---|
| Intel | oneVPL, do driver | Testado em uma Arc B580 |
| NVIDIA | NVENC, do driver (522.25 ou mais novo) | Escrito e testado contra um driver simulado. **Ainda não rodou em uma placa real** |
| AMD, Qualcomm e outras | Media Foundation, do Windows | Testado na Arc B580, com o codificador que a Intel registra no Windows |

O caminho do Windows também assume quando o do fabricante falha. AV1 existe a partir da Arc, da GeForce RTX 40 e da Radeon RX 7000. Nas outras placas, use HEVC ou H.264. Em **Geral > Testar este PC** o Latch mede tudo e escolhe.

Se você tem uma NVIDIA ou uma AMD, rode `latch-bench` em um terminal e abra uma issue com o resultado.

## Instalar

Baixe o `.msi` em [Releases](https://github.com/danieldimbarre/latch/releases) e abra. Ele instala só para o seu usuário e não pede administrador. O instalador ainda não é assinado, então o SmartScreen pode avisar.

## Compilar

É preciso o Rust estável e as ferramentas de C++ do Visual Studio, com o SDK do Windows.

```powershell
cargo build --release
```

Os três programas ficam em `target\release`: `latch.exe`, `latch-settings.exe` e `latch-bench.exe`. Deixe-os na mesma pasta.

## Usar

Abra o `latch.exe`. O ícone aparece na bandeja e a gravação começa. O atalho padrão para salvar é `Alt+F10`. Um clique no ícone abre as configurações, e abrir o `latch.exe` de novo faz o mesmo.

Pela linha de comando:

| Comando | Efeito |
|---|---|
| `latch --save` | Salva o buffer inteiro |
| `latch --save 30` | Salva os últimos 30 segundos |
| `latch --quit` | Encerra |
| `latch --config <arquivo>` | Usa outro arquivo de configuração |

A configuração fica em `%APPDATA%\Latch\config.toml` e o log ao lado dela. Sem escolha sua, os clipes vão para `Vídeos\Latch`.

## Organização

| Crate | Papel |
|---|---|
| `core` | Buffer circular, configuração, atalhos, relógio e mensagens entre os dois programas |
| `capture` | Captura da tela e conversão na GPU |
| `encode` | Codificadores de vídeo, atrás de uma interface comum |
| `audio` | Faixas de áudio por WASAPI e AAC do Windows |
| `mux` | Cabeçalho MP4 escrito em volta dos blocos do buffer |
| `daemon` | O `latch.exe`: bandeja, atalhos, gravação e clipes |
| `settings` | O `latch-settings.exe` |
| `bench` | O `latch-bench.exe`, que testa o PC e sugere a configuração |

Veja [docs/arquitetura.md](docs/arquitetura.md) para o caminho de um quadro, da tela até o arquivo.

## Testes

```powershell
cargo test --workspace
```

Os testes que precisam da placa de vídeo, da tela ou do som ficam de fora por padrão:

```powershell
cargo test --workspace -- --ignored --test-threads=1
```
