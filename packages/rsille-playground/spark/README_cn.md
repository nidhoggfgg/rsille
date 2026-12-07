# rsille spark

Spark 为 shell 中的打字、光标移动和命令补全加上动画。

[安装指南](../README_cn.md#安装) · [配置](#配置特效) · [排错](#升级与配置排错) · [English](README.md)

## 一条命令体验

在 macOS 或 Linux 的 bash、fish 或 zsh 终端中粘贴：

```sh
curl -fsSL https://rsille.vercel.app/spark.sh | sh
```

启动器会下载并校验适合本机的可执行文件。连续打几个字母，再按退格看效果。按 `Ctrl+]` 返回原来的 shell，启动器会清理临时下载。

## 按操作预览特效

### 打字

| 特效 | 动画预览 |
| --- | --- |
| `scope` · 默认开启<br>绿色波形随连续击键的间隔起伏，停手后逐渐变平。 | ![scope 特效动画](previews/scope.gif) |
| `ember`<br>新输入的字符泛起琥珀色余光，随后冷却。 | ![ember 特效动画](previews/ember.gif) |
| `fountain`<br>每次击键，几束彩色喷泉从光标旁散开。 | ![fountain 特效动画](previews/fountain.gif) |
| `relay`<br>快速连打至少三个字符，蓝色电脉冲沿击键位置传递。 | ![relay 特效动画](previews/relay.gif) |

### ← / → 逐字移动

| 特效 | 动画预览 |
| --- | --- |
| `chevron` · 默认开启<br>光标每移动一格，旁边就闪过一个指向移动方向的小箭头。 | ![chevron 特效动画](previews/chevron.gif) |

### Home / End 或按词跳转

| 特效 | 动画预览 |
| --- | --- |
| `comet` · 默认开启<br>彗星拖着亮尾，在同一行的两个光标位置间划出弧线。 | ![comet 特效动画](previews/comet.gif) |
| `shadow` · 默认开启<br>同一行内长跳时，暗影沿着文字掠过，随后消散。 | ![shadow 特效动画](previews/shadow.gif) |
| `grapple` · 默认开启<br>钩索甩向同一行内的新光标位置。 | ![grapple 特效动画](previews/grapple.gif) |
| `portals`<br>起点打开紫色光门，落点亮起绿色光门，也支持跨行跳转。 | ![portals 特效动画](previews/portals.gif) |
| `lightcycle`<br>光点拐过两个直角，身后的青色光墙从起点收回，也支持跨行跳转。 | ![lightcycle 特效动画](previews/lightcycle.gif) |
| `comic-panels`<br>跨行长跳时，起点出现速度线，落点亮起斜分镜和四角星。 | ![comic-panels 特效动画](previews/comic-panels.gif) |

### Tab 补全

| 特效 | 动画预览 |
| --- | --- |
| `overprint` · 默认开启<br>品红与青色的字影套印在补全的字符上。 | ![overprint 特效动画](previews/overprint.gif) |
| `hard-drop` · 默认开启<br>错落的方块落进空心槽位，露出补全的文字。 | ![hard-drop 特效动画](previews/hard-drop.gif) |
| `flipboard`<br>翻页牌依次翻动，显示补全的字符。 | ![flipboard 特效动画](previews/flipboard.gif) |
| `zipper`<br>两排拉链齿沿着新增文字逐格合拢。 | ![zipper 特效动画](previews/zipper.gif) |
| `inkbrush`<br>一道飞白笔触扫出补全的字符。 | ![inkbrush 特效动画](previews/inkbrush.gif) |
| `terrain-scan`<br>青色扫描线扫过新增文字，在每个新出现的路径分隔符处竖起琥珀色短标。 | ![terrain-scan 特效动画](previews/terrain-scan.gif) |

### 退格

| 特效 | 动画预览 |
| --- | --- |
| `vortex` · 默认开启<br>退格时，光标旁卷起琥珀色旋涡。 | ![vortex 特效动画](previews/vortex.gif) |
| `chomp`<br>黄色小嘴咬合一次，连续退格时沿文字向左移动。 | ![chomp 特效动画](previews/chomp.gif) |

### 向前删除

| 特效 | 动画预览 |
| --- | --- |
| `shatter` · 默认开启<br>向前删除时，玫红色碎片从删除位置飞散。 | ![shatter 特效动画](previews/shatter.gif) |

### Ctrl+W 剪词

| 特效 | 动画预览 |
| --- | --- |
| `slash` · 默认开启<br>斜刃将剪掉的字符切成红色的两半，取回时可用 rejoin 将它们拼合。 | ![slash 特效动画](previews/slash.gif) |
| `swallow`<br>鳄鱼一口吞下剪掉的词，取回时可用 release 让它吐回。 | ![swallow 特效动画](previews/swallow.gif) |
| `gravity-well`<br>剪掉的字符螺旋卷入中心，搭配 gravity-return 可以在取回时看到它们飞回。 | ![gravity-well 特效动画](previews/gravity-well.gif) |
| `rollup`<br>小球从词尾向左滚动，卷走沿途的字符，搭配 unroll 可以反向铺回。 | ![rollup 特效动画](previews/rollup.gif) |

### Ctrl+Y 取回或从剪贴板粘贴

用 Ctrl+V 在 shell 中粘贴，或通过终端的粘贴快捷键（如 Cmd+V、Ctrl+Shift+V）发送括号粘贴时，都会使用这组特效。

| 特效 | 动画预览 |
| --- | --- |
| `rejoin` · 默认开启<br>每个字符被切开的红色半片重新拼合。 | ![rejoin 特效动画](previews/rejoin.gif) |
| `release`<br>鳄鱼把字符逐个吐回命令行。 | ![release 特效动画](previews/release.gif) |
| `gravity-return`<br>字符从中心旋出，飞回原来的位置。 | ![gravity-return 特效动画](previews/gravity-return.gif) |
| `unroll`<br>小球反向滚动，将字符逐个铺回。 | ![unroll 特效动画](previews/unroll.gif) |

### 输入空格

| 特效 | 动画预览 |
| --- | --- |
| `ripples` · 默认开启<br>空格旁泛起两圈向外扩散的涟漪。 | ![ripples 特效动画](previews/ripples.gif) |
| `seismic`<br>在至少四个连续非空白字符后输入空格，亮点收拢、停顿，再向两侧迸出冰蓝色冲击波。 | ![seismic 特效动画](previews/seismic.gif) |

### ↑ / ↓ 切换历史命令

| 特效 | 动画预览 |
| --- | --- |
| `tape-seek` · 默认开启<br>一道扫描带扫过历史命令，像录像带快进或倒带。 | ![tape-seek 特效动画](previews/tape-seek.gif) |
| `etching` · 默认开启<br>相同的前缀保持不动，变化的文字以黑白网点显影。 | ![etching 特效动画](previews/etching.gif) |
| `hard-cut` · 默认开启<br>钴蓝色旧字和相向运动的色带切出新命令，反向翻找时色带换向。 | ![hard-cut 特效动画](previews/hard-cut.gif) |
| `pages`<br>三道彩色页边依次向上卷起。 | ![pages 特效动画](previews/pages.gif) |
| `dither-drift`<br>终端前景色的网点随翻找方向扫过变化的文字。 | ![dither-drift 特效动画](previews/dither-drift.gif) |

### Ctrl+T 交换相邻字符

| 特效 | 动画预览 |
| --- | --- |
| `cube-turn` · 默认开启<br>两个字符绕亮棱翻转，落在彼此原来的位置上。 | ![cube-turn 特效动画](previews/cube-turn.gif) |
| `crossing`<br>两颗火花沿两侧弧线交换位置。 | ![crossing 特效动画](previews/crossing.gif) |

## 启动 Spark

Spark 支持 macOS 和 Linux 上的 bash、fish 和 zsh。

安装后，在终端启动 Spark：

```sh
rsille spark
```

连续输入 `echo spark` 看绿色波形，再按一下退格键看琥珀色旋涡。按 `Ctrl+]` 退出 Spark 会话。

## 配置特效

在终端打开特效选择器：

```sh
rsille spark config
```

按 ↑ / ↓ 选中特效即可看到动画，PgUp / PgDn 翻页。按空格切换当前特效的开关，按 `r` 恢复该项的默认设置。Enter 保存，Esc 放弃修改。下次启动 Spark 时，设置生效。

按 `+` 或 `-` 可以调整输入行下方的留白（默认 0 行）。例如，把留白加到 3 行，`fountain` 喷泉在屏幕底部也有空间向下展开。执行命令和使用全屏程序时仍可用满终端高度。

按 `c` 可以切换动画是否临时覆盖终端中已有的输出并在之后恢复（默认开启）。关闭后，动画会避让或仅给原有文字染色，避免影响阅读。

选择器将改动保存到 `$XDG_CONFIG_HOME/rsille/spark.toml`（默认 `~/.config/rsille/spark.toml`）。也可以直接编辑文件，例如：

```toml
bottom_margin = 3
cover_output = false

[effects]
shadow = false
ripples = false
```

具体按键取决于 shell 绑定。

## 升级与配置排错

升级后，新特效会使用各自的默认值。旧版本会跳过不认识的特效名，并在保存时保留这些设置。如果读取或解析配置出错，Spark 会提示原因并按默认设置启动。此时运行 `rsille spark config` 可查看出错的文件路径，修正后即可继续编辑。

[← 返回 Playground 总览](../README_cn.md)
