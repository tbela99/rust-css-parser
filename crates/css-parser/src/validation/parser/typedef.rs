//! Port of `src/validation/parser/typedef.ts`.

#[allow(non_snake_case)]
/// types of the tokens of a syntax
pub mod ValidationTokenEnum {
    /// root of a parsed syntax: its children are the tokens of the definition
    pub const Root: u8 = 0;
    /// keyword, matched literally: `auto` in `auto | <length>`
    pub const Keyword: u8 = 1;
    /// type: `<length>`, `<color>`. a range is stored in `range`: `<length [0,∞]>`
    pub const PropertyType: u8 = 2;
    /// syntax of a property, quoted in the angle brackets: `<'margin-top'>`
    pub const DeclarationType: u8 = 3;
    /// at-rule name: `@media`
    pub const AtRule: u8 = 4;
    /// syntax of a function, in the angle brackets: `<rgb()>`, `<light-dark()>`
    pub const FunctionDefinition: u8 = 5;
    /// `[`, start of a group. replaced by a `ValidationTokenEnum.Bracket` token when the group is parsed
    pub const OpenBracket: u8 = 6;
    /// `]`, end of a group
    pub const CloseBracket: u8 = 7;
    /// `(`, start of the arguments of a function or of a parenthesized group
    pub const OpenParenthesis: u8 = 8;
    /// `)`, end of the arguments of a function or of a parenthesized group
    pub const CloseParenthesis: u8 = 9;
    /// `,` separator
    pub const Comma: u8 = 10;
    /// `|` combinator: exactly one of the values. replaced by a `ValidationTokenEnum.PipeToken` token when the syntax
    /// is parsed
    pub const Pipe: u8 = 11;
    /// `||` combinator: one or more of the values, in any order. replaced by a `ValidationTokenEnum.ColumnToken` token
    /// when the syntax is parsed
    pub const Column: u8 = 12;
    /// `*` multiplier: zero or more times. sets `isRepeatable` on the previous token
    pub const Star: u8 = 13;
    /// `{`, start of a range multiplier `{1,4}` or of the block of an at-rule
    pub const OpenCurlyBrace: u8 = 14;
    /// `}`, end of a range multiplier `{1,4}` or of the block of an at-rule. the range multiplier is stored in `match`
    /// of the previous token
    pub const CloseCurlyBrace: u8 = 15;
    /// `#` multiplier: one or more comma separated times. sets `isList` on the previous token
    pub const HashMark: u8 = 16;
    /// `?` multiplier: optional. sets `isOptional` on the previous token
    pub const QuestionMark: u8 = 17;
    /// function, with its arguments in `chi`: `rgb( <number>{3} )`
    pub const Function: u8 = 18;
    /// number: the bounds of a range multiplier `{1,4}` or of a range `[0,10]`
    pub const Number: u8 = 19;
    /// whitespace: values separated by a whitespace are matched in order
    pub const Whitespace: u8 = 20;
    /// parenthesized group, with its tokens in `chi`
    pub const Parenthesis: u8 = 21;
    /// group, with its tokens in `chi`: `[ <length> | auto ]`
    pub const Bracket: u8 = 22;
    /// block of an at-rule, with its tokens in `chi`: `{ <declaration-list> }`
    pub const Block: u8 = 23;
    /// `+` multiplier: one or more times. sets `isRepeatableAtLeastOnce` on the previous token
    pub const Plus: u8 = 24;
    /// `/` separator: `<'background-position'> / <'background-size'>`
    pub const Separator: u8 = 25;
    /// `!` multiplier: the group must match at least one value. sets `isMandatatoryGroup` on the previous token
    pub const Exclamation: u8 = 26;
    /// `&&` combinator: every value, in any order. replaced by a `ValidationTokenEnum.AmpersandToken` token when the
    /// syntax is parsed
    pub const Ampersand: u8 = 27;
    /// alternatives of a `|` combinator, in `chi`: exactly one of them matches
    pub const PipeToken: u8 = 28;
    /// alternatives of a `||` combinator, in `chi`: one or more of them match, in any order
    pub const ColumnToken: u8 = 29;
    /// operands of a `&&` combinator, in `l` and `r`: every one of them matches, in any order
    pub const AmpersandToken: u8 = 30;
    /// parenthesized group of the prelude of an at-rule, with its tokens in `chi`: `( <media-feature> )`
    pub const Parens: u8 = 31;
    /// pseudo-class or pseudo-element: `:hover`, `::before`
    pub const PseudoClassToken: u8 = 32;
    /// functional pseudo-class, with its arguments in `chi`: `:not( <complex-selector-list> )`
    pub const PseudoClassFunctionToken: u8 = 33;
    /// quoted string, matched literally: `'+'`
    pub const StringToken: u8 = 34;
    /// definition of an at-rule, with its prelude in `prelude` and its block in `chi`
    pub const AtRuleDefinition: u8 = 35;
    /// declaration name, followed by a colon: `name:`
    pub const DeclarationNameToken: u8 = 36;
    /// declaration of the block of an at-rule: its name in `nam`, its syntax in `val`
    pub const DeclarationDefinitionToken: u8 = 37;
    /// `;`, end of a declaration or of an at-rule without a block
    pub const SemiColon: u8 = 38;
    /// single character, matched literally
    pub const Character: u8 = 39;
    /// `∞`, unbounded maximum of a range multiplier `{1,∞}` or of a range `[0,∞]`
    pub const InfinityToken: u8 = 40;
    /// `<`, start of a type, a property syntax or a function syntax. replaced by a `ValidationTokenEnum.PropertyType`,
    /// `ValidationTokenEnum.DeclarationType` or `ValidationTokenEnum.FunctionDefinition` token when the syntax is
    /// parsed
    pub const LessThan: u8 = 41;
    /// `>`, end of a type, a property syntax or a function syntax
    pub const GreaterThan: u8 = 42;
    /// end of token stream
    pub const EOF: u8 = 43;
    /// optional group or tokens, used to group validation tokens
    pub const OptionalGroupToken: u8 = 44;
    /// dimension token
    pub const Dimension: u8 = 45;
    /// `† `: no whitespace is allowed between the values
    pub const DisallowWhitespace: u8 = 46;
    /// `:` separator: `<ident-token> : <declaration-value>?`
    pub const Colon: u8 = 47;

    /// member name of a value
    pub fn name(value: u8) -> Option<&'static str> {
        match value {
            0 => Some("Root"),
            1 => Some("Keyword"),
            2 => Some("PropertyType"),
            3 => Some("DeclarationType"),
            4 => Some("AtRule"),
            5 => Some("FunctionDefinition"),
            6 => Some("OpenBracket"),
            7 => Some("CloseBracket"),
            8 => Some("OpenParenthesis"),
            9 => Some("CloseParenthesis"),
            10 => Some("Comma"),
            11 => Some("Pipe"),
            12 => Some("Column"),
            13 => Some("Star"),
            14 => Some("OpenCurlyBrace"),
            15 => Some("CloseCurlyBrace"),
            16 => Some("HashMark"),
            17 => Some("QuestionMark"),
            18 => Some("Function"),
            19 => Some("Number"),
            20 => Some("Whitespace"),
            21 => Some("Parenthesis"),
            22 => Some("Bracket"),
            23 => Some("Block"),
            24 => Some("Plus"),
            25 => Some("Separator"),
            26 => Some("Exclamation"),
            27 => Some("Ampersand"),
            28 => Some("PipeToken"),
            29 => Some("ColumnToken"),
            30 => Some("AmpersandToken"),
            31 => Some("Parens"),
            32 => Some("PseudoClassToken"),
            33 => Some("PseudoClassFunctionToken"),
            34 => Some("StringToken"),
            35 => Some("AtRuleDefinition"),
            36 => Some("DeclarationNameToken"),
            37 => Some("DeclarationDefinitionToken"),
            38 => Some("SemiColon"),
            39 => Some("Character"),
            40 => Some("InfinityToken"),
            41 => Some("LessThan"),
            42 => Some("GreaterThan"),
            43 => Some("EOF"),
            44 => Some("OptionalGroupToken"),
            45 => Some("Dimension"),
            46 => Some("DisallowWhitespace"),
            47 => Some("Colon"),
            _ => None,
        }
    }
}

/// keys of the validation config object
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ValidationSyntaxGroupEnum {
    /// property syntaxes, keyed by the property name: `margin-top`, referenced as `<'margin-top'>`
    Declarations,
    /// the functions
    Functions,
    /// function and type syntaxes, keyed by their name without the angle brackets: `rgb()` for `<rgb()>`
    Syntaxes,
    /// value types, keyed by their name without the angle brackets (`color` for `<color>`). referenced as `Syntaxes`
    Types,
    /// pseudo-class and pseudo-element syntaxes, keyed by their name: `:hover`, `::before`, `:not()`
    Selectors,
    /// at-rule syntaxes, keyed by the at-rule name with its `@`: `@media`. the descriptors of an at-rule are stored in
    /// its `descriptors`
    AtRules,
    /// names of the dimension units: `px`, `em`, `Hz`
    Units,
    /// language codes, used to validate the `<language-code>` type: `en`, `fr-CA`
    Languages,
    /// media features, keyed by their name: their value type (see `MediaFeatureType`), category and status
    MediaFeatures,
}

impl ValidationSyntaxGroupEnum {
    /// the name of the group in `validation.json`
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Declarations => "declarations",
            Self::Functions => "functions",
            Self::Syntaxes => "syntaxes",
            Self::Types => "types",
            Self::Selectors => "selectors",
            Self::AtRules => "atRules",
            Self::Units => "units",
            Self::Languages => "languages",
            Self::MediaFeatures => "mediaFeatures",
        }
    }
}

/// types of media features
#[allow(non_snake_case)]
pub mod MediaFeatureType {
    /// the value is `0` or `1`, or the feature is used without a value: `(grid: 1)`, `(grid)`
    pub const BooleanType: &str = "boolean";
    /// the value is an integer: `(color: 8)`, `(min-color-index: 256)`
    pub const IntergerType: &str = "integer";
    /// the value is one of the keywords of the feature: `(orientation: landscape)`, `(any-hover: hover)`
    pub const KeywordType: &str = "keyword";
    /// the value is a length, or `0`: `(width >= 600px)`, `(height > 0)`
    pub const LengthType: &str = "length";
    /// the value is a number: `(-webkit-device-pixel-ratio: 2)`
    pub const NumberType: &str = "number";
    /// the value is a ratio `<number> / <number>`, or a number: `(aspect-ratio: 16/9)`, `(min-aspect-ratio: 1)`
    pub const RatioType: &str = "ratio";
    /// the value is a resolution: `(min-resolution: 2dppx)`
    pub const ResolutionType: &str = "resolution";
    /// the value is a string: `(-moz-os-version: "windows-win10")`
    pub const StringType: &str = "string";
}
