//! 命令中文名的拼音：不切换到中文输入法也能搜到命令。

use super::*;

impl Action {
    /// 返回命令中文名的全拼和首字母，以空格分隔；在命令面板中输入拼音也能搜到该命令。
    ///
    /// 名字带前缀时，去掉前缀的部分再写一遍，如「终端：重命名」输入 `cmm` 也能搜到。多音字按名字中
    /// 的读音写，如「重命名」是 `chongmingming`。命令的中文名改动时，这里要一起改。
    pub fn pinyin(self) -> &'static str {
        use Action::*;
        match self {
            ShowCommands => "xianshisuoyoumingling xssyml",
            QuickOpen => "zhuandaowenjian zdwj",
            GoToSymbol => "zhuandaowenjianzhongdefuhao zdwjzdfh",
            GoToLine => "zhuandaohang zdh",
            GoToDefinition => "zhuandaodingyi zddy",
            GoToDefinitionBeside => "zaicebiandakaidingyi zcbdkdy",
            GoToImplementation => "zhuandaoshixian zdsx",
            GoToSupertypes => "zhuandaofujileixing zdfjlx",
            GoToDeclaration => "zhuandaoshengming zdsm",
            GoToTypeDefinition => "zhuandaoleixingdingyi zdlxdy",
            SwitchHeaderSource => "qiehuantouwenjianyuanwenjian qhtwjywj",
            GoToRelatedFile => "zhuandaoxiangguanwenjian zdxgwj",
            OpenLink => "dakailianjie dklj",
            FindReferences => "chazhaoyinyong czyy",
            GoBack => "houtui ht",
            GoForward => "qianjin qj",
            JumpHistory => "xianshitiaozhuanlishi xstzls",
            Settings => "shezhi sz",
            ExportSettings => "daochushezhi dcsz",
            OpenConfigFile => "dakaiquanjupeizhiwenjian dkqjpzwj",
            OpenProjectConfigFile => "dakaixiangmupeizhiwenjian dkxmpzwj",
            ImportSettings => "daorushezhi drsz",
            ReleaseNotes => "gengxinrizhi gxrz",
            RecentNotices => "zuijindetishi zjdts",
            KeyboardShortcuts => "kuaijiejian kjj",
            RecordKeys => "luzhianjian lzaj",
            NewPlugin => "chajianxinjianchajian cjxjcj xinjianchajian xjcj",
            NewCodePlugin => "chajianxinjiandaimachajian cjxjdmcj xinjiandaimachajian xjdmcj",
            EditSnippets => "bianjidaimapianduan bjdmpd",
            EditProjectSnippets => "bianjixiangmudaimapianduan bjxmdmpd",
            NewFile => "xinjianwenjian xjwj",
            NewFileInCurrentFolder => "zaidangqianmuluxiaxinjianwenjian zdqmlxxjwj",
            NewFileInRoot => "zaigenmuluxinjianwenjian zgmlxjwj",
            NewWindow => "xinjianchuangkou xjck",
            ReloadFromDisk => "congcipanchongxinjiazai ccpcxjz",
            OpenFile => "dakai dk",
            OpenFolder => "dakaimulu dkml",
            OpenWslFolder => "dakaiwslmulu dkwslml",
            AddFolder => "tianjiamuludaoxiangmu tjmldxm",
            SaveProjectAs => "jiangxiangmulingcunwei jxmlcw",
            OpenProject => "dakaixiangmu dkxm",
            RemoteConnect => "yuanchenglianjiedaosshzhuji ycljdsshzj lianjiedaosshzhuji ljdsshzj",
            RemoteDisconnect => "yuanchengduankailianjie ycdklj duankailianjie dklj",
            RemoteForwardPort => "yuanchengzhuanfaduankou yczfdk zhuanfaduankou zfdk",
            OpenRecent => "dakaizuijindexiangmu dkzjdxm",
            ClearRecent => "qingkongzuijinliebiao qkzjlb",
            OpenRecentFile => "dakaizuijindewenjian dkzjdwj",
            Save => "baocun bc",
            SaveWithoutFormatting => "baocundanbugeshihua bcdbgsh",
            SaveAs => "lingcunwei lcw",
            SaveAll => "quanbubaocun qbbc",
            CloseTab => "guanbibiaoqianye gbbqy",
            CloseOtherTabs => "guanbiqitabiaoqianye gbqtbqy",
            CloseAllTabs => "guanbisuoyoubiaoqianye gbsybqy",
            TogglePinTab => "qiehuangudingbiaoqianye qhgdbqy",
            ReopenClosed => "chongxindakaiguanbidebiaoqianye cxdkgbdbqy",
            NextTab => "xiayigebiaoqianye xygbqy",
            PreviousTab => "shangyigebiaoqianye sygbqy",
            FocusTab1 => "zhuandaodi1gebiaoqianye zdd1gbqy",
            FocusTab2 => "zhuandaodi2gebiaoqianye zdd2gbqy",
            FocusTab3 => "zhuandaodi3gebiaoqianye zdd3gbqy",
            FocusTab4 => "zhuandaodi4gebiaoqianye zdd4gbqy",
            FocusTab5 => "zhuandaodi5gebiaoqianye zdd5gbqy",
            FocusTab6 => "zhuandaodi6gebiaoqianye zdd6gbqy",
            FocusTab7 => "zhuandaodi7gebiaoqianye zdd7gbqy",
            FocusTab8 => "zhuandaodi8gebiaoqianye zdd8gbqy",
            FocusTab9 => "zhuandaodi9gebiaoqianye zdd9gbqy",
            SelectLastTab => "zhuandaozuihouyigebiaoqianye zdzhygbqy",
            SwitchTab => "anzuijinshiyongqiehuanbiaoqianye azjsyqhbqy",
            SwitchTabBack => "anzuijinshiyongfanxiangqiehuanbiaoqianye azjsyfxqhbqy",
            SplitRight => "xiangyouchaifen xycf",
            SplitDown => "xiangxiachaifen xxcf",
            MoveToSplitRight => "yidaoyoucexinchuangge ydycxcg",
            MoveToSplitDown => "yidaoxiafangxinchuangge ydxfxcg",
            MoveToNewWindow => "yidaoxinchuangkou ydxck",
            CopyToNewWindow => "fuzhidaoxinchuangkou fzdxck",
            MoveToOtherWindow => "yidaoqitachuangkou ydqtck",
            Unsplit => "hebingquanbuchuangge hbqbcg",
            NextPane => "xiayigechuangge xygcg",
            PreviousPane => "shangyigechuangge sygcg",
            ToggleExpandedPane => "qiehuanzhankaidangqianchuangge qhzkdqcg",
            CloseFolder => "guanbimulu gbml",
            CloseWindow => "guanbichuangkou gbck",
            CopyPath => "fuzhilujing fzlj",
            CopyRelativePath => "fuzhixiangduilujing fzxdlj",
            CopyFileName => "fuzhiwenjianming fzwjm",
            CopyAsPrompt => "fuzhiweitishici fzwtsc",
            CopyReference => "fuzhidaimayinyong fzdmyy",
            CopyAbsoluteReference => "fuzhidaimayinyongjueduilujing fzdmyyjdlj",
            RevealInFinder => {
                if cfg!(target_os = "macos") {
                    "zaifangdazhongxianshi zfdzxs"
                } else {
                    "zaiwenjianziyuanguanliqizhongxianshi zwjzyglqzxs zaimuluzhongxianshi zmlzxs"
                }
            }
            CopyActivePath => "fuzhidangqianwenjiandelujing fzdqwjdlj",
            CopyKeyPath => "fuzhijianlujing fzjlj",
            RevealActiveFile => {
                if cfg!(target_os = "macos") {
                    "zaifangdazhongxianshidangqianwenjian zfdzxsdqwj"
                } else {
                    "zaimuluzhongxianshidangqianwenjian zmlzxsdqwj"
                }
            }
            RevealActiveInTree => "zaiwenjianshuzhongdingweidangqianwenjian zwjszdwdqwj",
            OpenInTerminal => "zaiwaibuzhongduanzhongdakai zwbzdzdk",
            Restart => "chongxinqidong cxqd",
            Quit => "tuichu tc",
            Undo => "chexiao cx",
            Redo => "chongzuo cz",
            Cut => "jianqie jq",
            Copy => "fuzhi fz",
            Paste => "zhantie zt",
            SelectAll => "quanxuan qx",
            ToggleComment => "qiehuanhangzhushi qhhzs",
            ToggleBlockComment => "qiehuankuaizhushi qhkzs",
            MarkdownBold => "markdownqiehuancuti markdownqhct qiehuancuti qhct",
            MarkdownItalic => "markdownqiehuanxieti markdownqhxt qiehuanxieti qhxt",
            MarkdownCode => "markdownqiehuanhangneidaima markdownqhhndm qiehuanhangneidaima qhhndm",
            MarkdownStrikethrough => {
                "markdownqiehuanshanchuxian markdownqhscx qiehuanshanchuxian qhscx"
            }
            MarkdownHighlight => "markdownqiehuangaoliang markdownqhgl qiehuangaoliang qhgl",
            MarkdownHeading1 => "markdownyijibiaoti markdownyjbt yijibiaoti yjbt",
            MarkdownHeading2 => "markdownerjibiaoti markdownejbt erjibiaoti ejbt",
            MarkdownHeading3 => "markdownsanjibiaoti markdownsjbt sanjibiaoti sjbt",
            MarkdownHeading4 => "markdownsijibiaoti markdownsjbt sijibiaoti sjbt",
            MarkdownHeading5 => "markdownwujibiaoti markdownwjbt wujibiaoti wjbt",
            MarkdownHeading6 => "markdownliujibiaoti markdownljbt liujibiaoti ljbt",
            MarkdownParagraph => "markdownzhengwen markdownzw zhengwen zw",
            MarkdownQuote => "markdownqiehuanyinyong markdownqhyy qiehuanyinyong qhyy",
            MarkdownOrderedList => {
                "markdownqiehuanyouxuliebiao markdownqhyxlb qiehuanyouxuliebiao qhyxlb"
            }
            MarkdownBulletList => {
                "markdownqiehuanwuxuliebiao markdownqhwxlb qiehuanwuxuliebiao qhwxlb"
            }
            MarkdownToggleTask => {
                "markdownqiehuanrenwugouxuankuang markdownqhrwgxk qiehuanrenwugouxuankuang qhrwgxk"
            }
            MarkdownCodeBlock => "markdowndaimakuai markdowndmk daimakuai dmk",
            MarkdownMathBlock => "markdowngongshikuai markdowngsk gongshikuai gsk",
            MarkdownTable => "markdowncharubiaoge markdowncrbg charubiaoge crbg",
            MarkdownLink => "markdowncharulianjie markdowncrlj charulianjie crlj",
            MarkdownImage => "markdowncharutupian markdowncrtp charutupian crtp",
            MarkdownFocusMode => {
                "markdownqiehuanzhuanzhumoshi markdownqhzzms qiehuanzhuanzhumoshi qhzzms"
            }
            LatexFocusMode => "latexqiehuanzhuanzhumoshi latexqhzzms qiehuanzhuanzhumoshi qhzzms",
            MarkdownTypewriterMode => {
                "markdownqiehuandazijimoshi markdownqhdzjms qiehuandazijimoshi qhdzjms"
            }
            MarkdownPastePlain => {
                "markdownzhantieweichunwenben markdownztwcwb zhantieweichunwenben ztwcwb"
            }
            DeleteLine => "shanchuhang sch",
            DeleteAllLeft => "shanchudaohangshou scdhs",
            CursorLeft => "guangbiaozuoyi gbzy",
            CursorRight => "guangbiaoyouyi gbyy",
            CursorUp => "guangbiaoshangyi gbsy",
            CursorDown => "guangbiaoxiayi gbxy",
            CursorHome => "guangbiaoyidaohangshou gbydhs",
            CursorEnd => "guangbiaoyidaohangwei gbydhw",
            CursorLineStart => "guangbiaoyidaozhenghangkaitou gbydzhkt",
            CursorLineEnd => "guangbiaoyidaozhenghangmowei gbydzhmw",
            CursorParagraphUp => "guangbiaoyidaoshangyiduanluo gbydsydl",
            CursorParagraphDown => "guangbiaoyidaoxiayiduanluo gbydxydl",
            SelectParagraphUp => "xuanzedaoshangyiduanluo xzdsydl",
            SelectParagraphDown => "xuanzedaoxiayiduanluo xzdxydl",
            DeleteLeft => "shanchuqianyigezifu scqygzf",
            DeleteRight => "shanchuhouyigezifu schygzf",
            DeleteAllRight => "shanchudaohangwei scdhw",
            CutToLineEnd => "jianqiedaohangwei jqdhw",
            TransposeLetters => "jiaohuanqianhoudezifu jhqhdzf",
            InsertLineBreak => "charuhuanhangguangbiaobudong crhhgbbd",
            InsertLineBelow => "zaixiafangcharuhang zxfcrh",
            InsertLineAbove => "zaishangfangcharuhang zsfcrh",
            ScrollToCenter => "guangbiaosuozaihanggundaozhongjian gbszhgdzj",
            ScrollLineUp => "xiangshanggundongyihang xsgdyh",
            ScrollLineDown => "xiangxiagundongyihang xxgdyh",
            IndentLines => "zengjiasuojin zjsj",
            OutdentLines => "jianshaosuojin jssj",
            MoveLinesUp => "xiangshangyidonghang xsydh",
            MoveLinesDown => "xiangxiayidonghang xxydh",
            CopyLinesUp => "xiangshangfuzhihang xsfzh",
            CopyLinesDown => "xiangxiafuzhihang xxfzh",
            DuplicateLineOrSelection => "chongfuhanghuosuoxuanneirong cfhhsxnr",
            JoinLines => "hebinghang hbh",
            ExpandSelection => "kuodaxuanqu kdxq",
            ShrinkSelection => "suoxiaoxuanqu sxxq",
            SelectLine => "xuanquzhenghang xqzh",
            AddCursorAbove => "zaishangfangtianjiaguangbiao zsftjgb",
            AddCursorBelow => "zaixiafangtianjiaguangbiao zxftjgb",
            AddNextOccurrence => "jiangxuanzetianjiadaoxiayigepipeixiang jxztjdxygppx",
            SkipToNextOccurrence => "jiangshangcixuanzeyidongdaoxiayigepipeixiang jscxzyddxygppx",
            SelectAllOccurrences => "xuanzesuoyoupipeixiang xzsyppx",
            RemoveSecondaryCursors => "zhibaoliuzhuguangbiao zblzgb",
            AddCursorsToLineEnds => "zaihangweitianjiaguangbiao zhwtjgb",
            CursorUndo => "chexiaoguangbiaocaozuo cxgbcz",
            CursorRedo => "chongzuoguangbiaocaozuo czgbcz",
            ColumnSelectUp => "liexuanzexiangshang lxzxs xiangshang xs",
            ColumnSelectDown => "liexuanzexiangxia lxzxx xiangxia xx",
            ColumnSelectLeft => "liexuanzexiangzuo lxzxz xiangzuo xz",
            ColumnSelectRight => "liexuanzexiangyou lxzxy xiangyou xy",
            JumpToBracket => "zhuandaokuohao zdkh",
            TransformToUppercase => "zhuanhuanweidaxie zhwdx",
            TransformToLowercase => "zhuanhuanweixiaoxie zhwxx",
            TransformToggleCase => "qiehuandaxiaoxie qhdxx",
            TransformToTitlecase => "zhuanhuanweicishouzimudaxie zhwcszmdx",
            SortLinesAscending => "anshengxupailiehang asxplh",
            SortLinesDescending => "anjiangxupailiehang ajxplh",
            RemoveDuplicateLines => "shanchuchongfuhang sccfh",
            RemoveBlankLines => "shanchukonghang sckh",
            TrimTrailingWhitespace => "caijianweisuikongge cjwskg",
            UnescapeUnicode => "unicodezhuanyizhuanweizifu unicodezyzwzf",
            EscapeUnicode => "zifuzhuanweiunicodezhuanyi zfzwunicodezy",
            PrettyPrintJson => "meihuajson mhjson",
            MinifyJson => "yasuojson ysjson",
            IndentUsingSpaces => "shiyongkonggesuojin sykgsj",
            IndentUsingTabs => "shiyongzhibiaofusuojin syzbfsj",
            ConvertIndentationToSpaces => "jiangsuojinzhuanhuanweikongge jsjzhwkg",
            ConvertIndentationToTabs => "jiangsuojinzhuanhuanweizhibiaofu jsjzhwzbf",
            DetectIndentation => "congneirongzhongjiancesuojinfangshi cnrzjcsjfs",
            ChangeEndOfLine => "genggaihangweixulie gghwxl",
            InsertSnippet => "charudaimapianduan crdmpd",
            ChangeLanguageMode => "genggaiwenjiandeyuyan ggwjdyy",
            Fold => "zhedie zd",
            Unfold => "zhankai zk",
            ToggleFold => "qiehuanzhedie qhzd",
            FoldRecursively => "yidiguifangshizhedie ydgfszd",
            UnfoldRecursively => "yidiguifangshizhankai ydgfszk",
            FoldAll => "quanbuzhedie qbzd",
            UnfoldAll => "quanbuzhankai qbzk",
            FoldLevel1 => "zhediejibie1 zdjb1",
            FoldLevel2 => "zhediejibie2 zdjb2",
            FoldLevel3 => "zhediejibie3 zdjb3",
            FoldLevel4 => "zhediejibie4 zdjb4",
            FoldLevel5 => "zhediejibie5 zdjb5",
            FoldLevel6 => "zhediejibie6 zdjb6",
            FoldLevel7 => "zhediejibie7 zdjb7",
            ToggleBookmark => "qiehuanshuqian qhsq",
            NextBookmark => "xiayigeshuqian xygsq",
            PreviousBookmark => "shangyigeshuqian sygsq",
            ListBookmarks => "liechushuqian lcsq",
            ClearBookmarks => "qingchusuoyoushuqian qcsysq",
            Format => "geshihuawendang gshwd",
            FormatSelection => "geshihuasuoxuanneirong gshsxnr",
            Fix => "xiufuwenti xfwt",
            CompareWithClipboard => "yujiantiebanbijiao yjtbbj",
            CompareWithSaved => "yuyibaocundebanbenbijiao yybcdbbbj",
            Find => "chazhao cz",
            Replace => "tihuan th",
            FindNext => "chazhaoxiayige czxyg",
            FindPrevious => "chazhaoshangyige czsyg",
            HighlightWord => "qiehuanguanjiancigaoliang qhgjcgl",
            ClearWordHighlights => "qingchuguanjiancigaoliang qcgjcgl",
            ReplaceOne => "tihuancichu thcc",
            ReplaceAll => "quanbutihuan qbth",
            SelectAllMatches => "xuanzesuoyouchazhaojieguo xzsyczjg",
            ToggleCase => "qufendaxiaoxie qfdxx",
            ToggleWord => "quanzipipei qzpp",
            ToggleRegex => "shiyongzhengzebiaodashi syzzbds",
            FilterLines => "zhixianshipipeidehang zxsppdh",
            FindInFiles => "zaiwenjianzhongchazhao zwjzcz",
            OpenSearchDialog => "zaiwenjianzhongchazhaoduihuakuang zwjzczdhk",
            ReplaceInFiles => "zaiwenjianzhongtihuan zwjzth",
            ReplaceAllInFiles => "zaiwenjianzhongquanbutihuan zwjzqbth",
            NextResult => "xiayigesousuojieguo xygssjg",
            PreviousResult => "shangyigesousuojieguo sygssjg",
            RenameFile => "chongmingming cmm",
            DeleteFile => "shanchu sc",
            DeleteFilePermanently => "yongjiushanchu yjsc",
            OpenSelected => "dakai dk",
            PreviewSelected => "dakaijiaodianbaoliuzaiwenjianshu dkjdblzwjs",
            FindInFolder => "zaimuluzhongchazhao zmlzcz",
            CollapseAllFolders => "zhediesuoyoumulu zdsyml",
            ToggleSidebar => "xianshihuoyincangcelan xshyccl",
            FocusSidebar => "jujiaodaocelan jjdcl",
            ShowFiles => "xianshihuoyincangwenjian xshycwj",
            ShowOutline => "xianshihuoyincangdagang xshycdg",
            ToggleProblems => "xianshihuoyincangwentimianban xshycwtmb",
            OpenInBrowser => "zailiulanqizhongdakai zllqzdk",
            IncreaseFontSize => "fangdazihao fdzh",
            DecreaseFontSize => "suoxiaozihao sxzh",
            ResetFontSize => "huanyuanzihao hyzh",
            ZoomIn => "fangdajiemian fdjm",
            ZoomOut => "suoxiaojiemian sxjm",
            ResetZoom => "huanyuanjiemiansuofang hyjmsf",
            ToggleFullScreen => "qiehuanquanping qhqp",
            ToggleAlwaysOnTop => "qiehuanchuangkouzhiding qhckzd",
            ThemeAuto => "zhutigensuixitong ztgsxt gensuixitong gsxt",
            ThemeLight => "zhutiqianse ztqs qianse qs",
            ThemeDark => "zhutishense ztss shense ss",
            ToggleStickyScroll => "qiehuannianzhigundong qhnzgd qiehuanzhanzhigundong qhzzgd",
            ToggleVimMode => "qiehuanvimmoshi qhvimms",
            ToggleWordWrap => "qiehuanzidonghuanhang qhzdhh",
            ToggleMinimap => "qiehuansuolvetu qhslt qiehuansuoluetu",
            ToggleLineNumbers => "xianshihuoyincanghanghao xshychh",
            ToggleStatusBar => "xianshihuoyincangzhuangtailan xshycztl",
            ToggleWhitespace => "qiehuanxianshikongbaifu qhxskbf",
            LspStart => "qidongyuyanfuwuqi qdyyfwq",
            LspStop => "tingzhiyuyanfuwuqi tzyyfwq",
            LspRestart => "chongxinqidongyuyanfuwuqi cxqdyyfwq",
            LspNextProblem => "xiayichuwenti xycwt",
            LspPreviousProblem => "shangyichuwenti sycwt",
            LspHover => "xianshiyuyanfuwuqishuoming xsyyfwqsm",
            LspComplete => "chufayuyanfuwuqibuquan cfyyfwqbq",
            LspCodeActions => "xianshidaimacaozuo xsdmcz",
            LspRename => "chongmingmingfuhao cmmfh",
            NextDifference => "xiayichugenggai xycgg",
            PreviousDifference => "shangyichugenggai sycgg",
            DiffCopyToLeft => "fuzhidaozuoce fzdzc",
            DiffCopyToRight => "fuzhidaoyouce fzdyc",
            NextDiffFile => "xiayigewenjian xygwj",
            PreviousDiffFile => "shangyigewenjian sygwj",
            ToggleDiffLayout => "qiehuanchayidanlanshitu qhcydlst",
            DiffOpenSource => "chayizhuandaoyuanwenjian cyzdywj zhuandaoyuanwenjian zdywj",
            GitShowChanges => "gitxianshichayi gitxscy xianshichayi xscy",
            GitShowAllChanges => {
                "gitxianshiweitijiaodegenggai gitxswtjdgg xianshiweitijiaodegenggai xswtjdgg"
            }
            GitToggleCombinedDiff => {
                "gitqiehuanhebingchayishitu gitqhhbcyst qiehuanhebingchayishitu qhhbcyst"
            }
            ChangesShowDiff => {
                "gitxianshixuanzhongwenjiandechayi gitxsxzwjdcy xianshixuanzhongwenjiandechayi xsxzwjdcy"
            }
            ChangesOpenSource => {
                "gitdakaixuanzhongdewenjian gitdkxzdwj dakaixuanzhongdewenjian dkxzdwj"
            }
            ChangesRollback => {
                "githuigunxuanzhongdewenjian githgxzdwj huigunxuanzhongdewenjian hgxzdwj"
            }
            GitShowLog => "gitxianshirizhi gitxsrz xianshirizhi xsrz",
            GitGoToRevision => {
                "gitzhuandaotijiaohaofenzhihuobiaoqian gitzdtjhfzhbq zhuandaotijiaohaofenzhihuobiaoqian zdtjhfzhbq"
            }
            GitRewordCommit => "gitbianjitijiaoshuoming gitbjtjsm bianjitijiaoshuoming bjtjsm",
            GitGoToChildCommit => "gitzhuandaozitijiao gitzdztj zhuandaozitijiao zdztj",
            GitGoToParentCommit => "gitzhuandaofutijiao gitzdftj zhuandaofutijiao zdftj",
            GitRefreshLog => "gitshuaxinrizhi gitsxrz shuaxinrizhi sxrz",
            GitShowOutput => "gitxianshishuchu gitxssc xianshishuchu xssc",
            GitGenerateCommitMessage => {
                "gitshengchengtijiaoxinxi gitsctjxx shengchengtijiaoxinxi sctjxx"
            }
            GitClone => "gitkelongcangku gitklck kelongcangku klck",
            GitInit => "gitchushihuacangku gitcshck chushihuacangku cshck",
            GitSwitchRepository => "gitqiehuancangku gitqhck qiehuancangku qhck",
            GitAddRepository => "gittianjiacangku gittjck tianjiacangku tjck",
            GitSwitchWorktree => "gitqiehuangongzuoshu gitqhgzs qiehuangongzuoshu qhgzs",
            GitNewWorktree => "gitxinjiangongzuoshu gitxjgzs xinjiangongzuoshu xjgzs",
            GitSwitchBranch => "gitqiehuanfenzhi gitqhfz qiehuanfenzhi qhfz",
            GitNewBranch => "gitxinjianfenzhi gitxjfz xinjianfenzhi xjfz",
            GitMergeBranch => "githebingfenzhi githbfz hebingfenzhi hbfz",
            GitFetch => "githuoqu githq huoqu hq",
            GitPull => "gitlaqu gitlq laqu lq",
            GitPullRebase => "gitlaqubingbianji gitlqbbj laqubingbianji lqbbj",
            GitPullFrom => "gitlaquzi gitlqz laquzi lqz",
            GitPush => "gittuisong gitts tuisong ts",
            GitPushTo => "gittuisongdao gittsd tuisongdao tsd",
            GitSync => "gittongbu gittb tongbu tb",
            GitStash => "gitchucanggenggai gitccgg chucanggenggai ccgg",
            GitStageAll => "gitzancunquanbugenggai gitzcqbgg zancunquanbugenggai zcqbgg",
            GitUnstageAll => {
                "gitquxiaozancunquanbugenggai gitqxzcqbgg quxiaozancunquanbugenggai qxzcqbgg"
            }
            GitStageFile => "gitzancundangqianwenjian gitzcdqwj zancundangqianwenjian zcdqwj",
            GitFileHistory => {
                "gitxianshidangqianwenjiandelishi gitxsdqwjdls xianshidangqianwenjiandelishi xsdqwjdls"
            }
            GitCompareWithBranch => "gityufenzhibijiao gityfzbj yufenzhibijiao yfzbj",
            GitCompareWithPrevious => {
                "gityushangyibanbenbijiao gitysybbbj yushangyibanbenbijiao ysybbbj"
            }
            GitSelectionHistory => {
                "gitxianshisuoxuandaimadelishi gitxssxdmdls xianshisuoxuandaimadelishi xssxdmdls"
            }
            GitBlame => "gitzhuhangzhuisu gitzhzs zhuhangzhuisu zhzs",
            ShowCommit => "gittijiao gittj tijiao tj",
            GitFocusChanges => "gitjujiaogaidongliebiao gitjjgdlb jujiaogaidongliebiao jjgdlb",
            GitRevertChange => {
                "githuigunguangbiaochudegenggai githggbcdgg huigunguangbiaochudegenggai hggbcdgg"
            }
            ToggleTerminal => "jujiaohuoyincangzhongduan jjhyczd",
            ToggleTerminalPanel => {
                "zhongduanxianshihuoyincangmianban zdxshycmb xianshihuoyincangmianban xshycmb"
            }
            ToggleOtherTerminalPanel => {
                "zhongduanzhankaihuoshouqilingyicemianban zdzkhsqlycmb zhankaihuoshouqilingyicemianban zkhsqlycmb"
            }
            EnableTerminal => {
                "zhongduanqiyongneizhizhongduan zdqynzzd qiyongneizhizhongduan qynzzd"
            }
            RunConfiguration => "yunxingdangqianpeizhi yxdqpz",
            RunCurrentFile => "yunxingdangqianwenjian yxdqwj",
            SelectPythonInterpreter => "xuanzepythonjieshiqi xzpythonjsq",
            StopConfiguration => "tingzhidangqianpeizhi tzdqpz",
            EditRunConfigurations => "bianjiyunxingpeizhi bjyxpz",
            StartDebugging => "kaishihuojixutiaoshi kshjxts",
            StopDebugging => "tingzhitiaoshi tzts",
            RestartDebugging => "chongxinkaishitiaoshi cxksts",
            PauseDebugging => "zantingtiaoshi ztts",
            StepOver => "danbutiaoguo dbtg",
            StepInto => "danbujinru dbjr",
            StepOut => "danbutiaochu dbtc",
            ToggleBreakpoint => "qiehuanduandian qhdd",
            ShowDebugPanel => "xianshitiaoshimianban xstsmb",
            SendHttpRequest => "fasongqingqiu fsqq",
            ClearTerminal => "zhongduanqingchu zdqc qingchu qc",
            TerminalCopy => "zhongduanfuzhi zdfz fuzhi fz",
            TerminalPaste => "zhongduanzhantie zdzt zhantie zt",
            NewTerminal => "xinjianzhongduan xjzd",
            CloseTerminal => "zhongduanguanbibiaoqianye zdgbbqy guanbibiaoqianye gbbqy",
            NextTerminal => "zhongduanxiayigebiaoqianye zdxygbqy xiayigebiaoqianye xygbqy",
            PreviousTerminal => "zhongduanshangyigebiaoqianye zdsygbqy shangyigebiaoqianye sygbqy",
            SplitTerminal => "chaifenzhongduan cfzd",
            SplitTerminalRight => "xiangyouchaifenzhongduan xycfzd",
            SplitTerminalDown => "xiangxiachaifenzhongduan xxcfzd",
            MoveTerminalToGroup => "zhongduanyidaoxinfenlan zdydxfl yidaoxinfenlan ydxfl",
            MoveTerminalToOtherDock => {
                "zhongduanyidaolingyicemianban zdydlycmb yidaolingyicemianban ydlycmb"
            }
            MoveTerminalToEditor => "zhongduanyidaobianjiqu zdydbjq yidaobianjiqu ydbjq",
            NewEditorTerminal => "zhongduanzaibianjiquxinjian zdzbjqxj zaibianjiquxinjian zbjqxj",
            NewSshTerminal => "zaisshzhujishangxinjianzhongduan zsshzjsxjzd",
            MoveTerminalToPanel => "zhongduanyidaomianban zdydmb yidaomianban ydmb",
            NextTerminalPane => "zhongduanzhongdexiayigechuangge zdzdxygcg",
            PreviousTerminalPane => "zhongduanzhongdeshangyigechuangge zdzdsygcg",
            FocusTerminal1 => {
                "zhongduanjujiaodi1gebiaoqianye zdjjd1gbqy jujiaodi1gebiaoqianye jjd1gbqy"
            }
            FocusTerminal2 => {
                "zhongduanjujiaodi2gebiaoqianye zdjjd2gbqy jujiaodi2gebiaoqianye jjd2gbqy"
            }
            FocusTerminal3 => {
                "zhongduanjujiaodi3gebiaoqianye zdjjd3gbqy jujiaodi3gebiaoqianye jjd3gbqy"
            }
            FocusTerminal4 => {
                "zhongduanjujiaodi4gebiaoqianye zdjjd4gbqy jujiaodi4gebiaoqianye jjd4gbqy"
            }
            FocusTerminal5 => {
                "zhongduanjujiaodi5gebiaoqianye zdjjd5gbqy jujiaodi5gebiaoqianye jjd5gbqy"
            }
            FocusTerminal6 => {
                "zhongduanjujiaodi6gebiaoqianye zdjjd6gbqy jujiaodi6gebiaoqianye jjd6gbqy"
            }
            FocusTerminal7 => {
                "zhongduanjujiaodi7gebiaoqianye zdjjd7gbqy jujiaodi7gebiaoqianye jjd7gbqy"
            }
            FocusTerminal8 => {
                "zhongduanjujiaodi8gebiaoqianye zdjjd8gbqy jujiaodi8gebiaoqianye jjd8gbqy"
            }
            FocusTerminal9 => {
                "zhongduanjujiaodi9gebiaoqianye zdjjd9gbqy jujiaodi9gebiaoqianye jjd9gbqy"
            }
            FindInTerminal => "zhongduanchazhao zdcz chazhao cz",
            MaximizeTerminal => "zhongduanzuidahuamianban zdzdhmb zuidahuamianban zdhmb",
            ScrollTerminalTop => "zhongduangundongdaodingbu zdgdddb gundongdaodingbu gdddb",
            ScrollTerminalBottom => "zhongduangundongdaodibu zdgdddb gundongdaodibu gdddb",
            ToggleTerminalPosition => {
                "zhongduanqiehuanmianbanweizhi zdqhmbwz qiehuanmianbanweizhi qhmbwz"
            }
            InstallShellCommand => {
                "shellminglinganzhuangwincmingling shellmlazwincml anzhuangwincmingling azwincml"
            }
            UninstallShellCommand => {
                "shellminglingxiezaiwincmingling shellmlxzwincml xiezaiwincmingling xzwincml"
            }
            RenameTerminal => "zhongduanchongmingming zdcmm chongmingming cmm",
            PreviousCommand => "zhongduanshangyitiaomingling zdsytml shangyitiaomingling sytml",
            NextCommand => "zhongduanxiayitiaomingling zdxytml xiayitiaomingling xytml",
            FoldOutput => {
                "zhongduanzhedieminglingdeshuchu zdzdmldsc zhedieminglingdeshuchu zdmldsc"
            }
            UnfoldOutput => {
                "zhongduanzhankaiminglingdeshuchu zdzkmldsc zhankaiminglingdeshuchu zkmldsc"
            }
            NextError => "zhongduanxiayichucuowu zdxyccw xiayichucuowu xyccw",
            PreviousError => "zhongduanshangyichucuowu zdsyccw shangyichucuowu syccw",
            SendToTerminal => {
                "zhongduanyunxingxuanzhongdedaima zdyxxzddm yunxingxuanzhongdedaima yxxzddm"
            }
            TogglePreview => "qiehuanyulan qhyl",
            ShowPreviewSource => "jinxianshiyuandaima jxsydm",
            ShowPreviewSplit => "fenlanxianshiyuandaimayuyulan flxsydmyyl",
            ShowPreviewOnly => "jinxianshiyulan jxsyl",
            PreviewWith => "xuanzeyulanfangshi xzylfs",
            RevealInPreview => "zaiyulanzhongxianshi zylzxs",
            GoToSource => "zhuandaoyuandaima zdydm",
            ToggleReadOnly => "qiehuanzhidu qhzd",
            ToggleReadOnlyAll => "qiehuanquanbuzhidu qhqbzd",
        }
    }
}
