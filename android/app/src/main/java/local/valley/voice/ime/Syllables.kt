package local.valley.voice.ime

/** 九键输入码的纯文字处理：数字是还没定读音的键，字母是已经在拼音栏选定的，`'` 分隔音节。 */
object Syllables {
    private const val ALL = "a ai an ang ao ba bai ban bang bao bei ben beng bi bian biang biao bie bin bing bo bu ca cai can cang cao ce " +
        "cei cen ceng cha chai chan chang chao che chen cheng chi chong chou chu chua chuai chuan chuang chui chun chuo " +
        "ci cong cou cu cuan cui cun cuo da dai dan dang dao de dei den deng di dia dian diao die ding diu dong dou du " +
        "duan dui dun duo e ei en eng er fa fan fang fei fen feng fo fou fu ga gai gan gang gao ge gei gen geng gong " +
        "gou gu gua guai guan guang gui gun guo ha hai han hang hao he hei hen heng hong hou hu hua huai huan huang hui " +
        "hun huo ji jia jian jiang jiao jie jin jing jiong jiu ju juan jue jun ka kai kan kang kao ke kei ken keng kong " +
        "kou ku kua kuai kuan kuang kui kun kuo la lai lan lang lao le lei leng li lia lian liang liao lie lin ling liu " +
        "lo long lou lu luan lun luo lv lve ma mai man mang mao me mei men meng mi mian miao mie min ming miu mo mou mu " +
        "na nai nan nang nao ne nei nen neng ni nian niang niao nie nin ning niu nong nou nu nuan nuo nv nve o ou pa " +
        "pai pan pang pao pei pen peng pi pian piao pie pin ping po pou pu qi qia qian qiang qiao qie qin qing qiong " +
        "qiu qu quan que qun ran rang rao re ren reng ri rong rou ru rua ruan rui run ruo sa sai san sang sao se sen " +
        "seng sha shai shan shang shao she shei shen sheng shi shou shu shua shuai shuan shuang shui shun shuo si song " +
        "sou su suan sui sun suo ta tai tan tang tao te tei teng ti tian tiao tie ting tong tou tu tuan tui tun tuo wa " +
        "wai wan wang wei wen weng wo wu xi xia xian xiang xiao xie xin xing xiong xiu xu xuan xue xun ya yan yang yao " +
        "ye yi yin ying yo yong you yu yuan yue yun za zai zan zang zao ze zei zen zeng zha zhai zhan zhang zhao zhe " +
        "zhei zhen zheng zhi zhong zhou zhu zhua zhuai zhuan zhuang zhui zhun zhuo zi zong zou zu zuan zui zun zuo"

    private const val KEYS = "22233344455566677778889999"

    fun digit(letter: Char): Char = KEYS[letter - 'a']

    private val byCode: Map<String, List<String>> by lazy { ALL.split(' ').groupBy { s -> s.map(::digit).joinToString("") } }

    /** 还没定读音的那一段在输入码里的位置。前 [from] 个字符已经选了字，不能再改读音。 */
    fun openRange(input: String, from: Int): IntRange? {
        val a = (from until input.length).firstOrNull { input[it].isDigit() } ?: return null
        var b = a
        while (b + 1 < input.length && input[b + 1].isDigit()) b++
        return a..b
    }

    /** 这一段数字开头能读成哪些音节，长的在前，最后是单个声母。 */
    fun readings(digits: String): List<String> {
        if (digits.isEmpty()) return emptyList()
        val out = ArrayList<String>()
        for (n in minOf(6, digits.length) downTo 1) byCode[digits.substring(0, n)]?.let(out::addAll)
        for (c in 'a'..'z') if (digit(c) == digits[0] && c !in "iuv" && c.toString() !in out) out.add(c.toString())
        return out
    }

    /** 选定读音：把对应的数字换成字母，后面还有内容就补分隔符。 */
    fun choose(input: String, open: IntRange, reading: String): String {
        val end = open.first + reading.length
        val rest = input.substring(end)
        return input.substring(0, open.first) + reading + (if (rest.isEmpty() || rest[0] == '\'') "" else "'") + rest
    }

    /** 退格。已选定的读音先整段退回数字，免得只剩半个音节。 */
    fun backspace(input: String): String {
        val s = input.trimEnd('\'')
        if (s.isEmpty()) return ""
        val start = s.indexOfLast { !it.isLetter() } + 1
        return (s.substring(0, start) + s.substring(start).map(::digit).joinToString("")).dropLast(1)
    }
}
