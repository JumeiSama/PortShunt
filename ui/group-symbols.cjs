'use strict';
// 只有构建器读取此表。显式列出映射避免整包引入 Lucide，客户端既不联网加载
// 外部图片，也不会把订阅给出的字符当成路径、HTML 或 SVG 使用。
const custom = {
  Plane: ['#126bd7','#58baff','<path d="M4 13 1 9.8l1-1.3 5 1.1L15 3q5-3 6.3-.5t-3.6 6.1l-5 3L6 16 2 17l-1-1z"/><path fill="var(--light)" d="M10 12 20 6l-4.5 14-3 .8zM10 8 3 3.5 6 2l9 3z"/>'],
  Globe: ['#098570','#48cdb1','<circle cx="12" cy="12" r="10.5"/><path fill="var(--light)" d="m4 6 3-3 5-1.4L15 4l-3 2-4 .5L6 10l2 1 3-1 5 3-2 4-3 4-2-1v-5l-3-2L2 9zm14-1 4 6-1 5-4-3-2-4z"/>'],
  Sparkles: ['#7852d4','#c187ff','<path d="M9 3C10 11 12 12 18 13.5 12 15 10.5 16 9 23 7.6 16 6 15 0 13.5 6 12 8 10 9 3Z"/><path fill="var(--light)" d="M18 0q1 5 6 6-5 1-6 6-1-5-6-6 5-1 6-6M19 16q.6 2.7 3.5 3.5Q20 20 19 23q-.8-3-3.5-3.5Q18 19 19 16Z"/>'],
  Clapperboard: ['#dd3d52','#ff8792','<rect x="2" y="9" width="20" height="13" rx="3"/><g transform="rotate(-12 2 8)" fill="var(--light)"><rect x="2" y="3.8" width="20" height="4.3" rx="1.2"/><path fill="currentColor" d="M4 3.8h3l-2 4.3H2zm7 0h3l-2 4.3H9zm7 0h3l-2 4.3h-3z"/></g><path fill="white" d="M10 12.2 16 15.5 10 19z"/>'],
  Send: ['#0085c5','#57ccff','<path d="M2 10 21 2q2-1 1.5 2L19 20q-.5 2-2.5 1L9 15l-6.5-2.5Q0 12 2 10"/><path fill="var(--light)" d="m7 14 12-8-9 10v5z"/><path fill="#005c99" d="m10 16 3 2-3 3z"/>'],
  Cloud: ['#4865bd','#89b4ff','<circle cx="15" cy="10" r="7.5" fill="var(--light)"/><path d="M6 20a5.5 5.5 0 1 1 .5-11 6 6 0 0 1 11 2 4.5 4.5 0 1 1 0 9z"/>'],
  Magnet: ['#d92d47','#ffad55','<path d="M3 4h6v10a3 3 0 0 0 6 0V4h6v10a9 9 0 0 1-18 0Z"/><path fill="var(--light)" d="M3 2h6v5H3zm12 0h6v5h-6z"/>'],
  AppWindow: ['#2878d6','#57bdfe','<rect x="2" y="2" width="9" height="9" rx="1.5"/><rect x="13" y="13" width="9" height="9" rx="1.5"/><g fill="var(--light)"><rect x="2" y="13" width="9" height="9" rx="1.5"/><rect x="13" y="2" width="9" height="9" rx="1.5"/></g>'],
  Apple: ['#159261','#79c644','<path d="M12 7c5-3 8-1 9 1-4 2-4 7 0 8-3 9-5 5-9 5-3 0-5 4-9-5C0 8 6 4 12 7"/><path fill="var(--light)" d="M12 6Q12 1 17 1Q17 6 12 6"/>'],
  Target: ['#dd3550','#ff8994','<circle cx="11" cy="13" r="10"/><circle cx="11" cy="13" r="7" fill="white"/><circle cx="11" cy="13" r="4"/><path d="m10 13 8-8V3l4-3v3h2l-3 4-2 .3-7 7z" fill="var(--light)"/>'],
  Megaphone: ['#dd3d52','#fa915e','<path d="M5 14h5l1 7H7zM1 10a3 3 0 0 1 3-3h7l9-4v16l-9-5H4a3 3 0 0 1-3-3z"/><ellipse fill="var(--light)" cx="20" cy="11" rx="3" ry="8"/>'],
  Zap: ['#de7606','#ffc043','<path d="M14 0 2 14h8L8 24 22 9H13z"/><path d="M14 0 2 14l11-5z" fill="var(--light)"/>'],
  Wind: ['#2685ba','#76ccf5','<path d="M2 9h12a4 4 0 1 0-4-4h2a2 2 0 1 1 2 2H2zm-1 5h18a4 4 0 1 0-1-8l-.2 2a2 2 0 1 1 1.2 3.5H1z"/><path fill="var(--light)" d="M4 16h10a4 4 0 1 1-4 4h2a2 2 0 1 0 2-2H4z"/>'],
  Rocket: ['#3e65de','#6ec6ff','<path d="M5 12 3 11l2-3 5-1Q14 1 23 1q0 9-6 13l-1 5-3 2-1-3z"/><circle fill="white" cx="16" cy="8" r="2.5"/><path fill="var(--light)" d="m4 14 5 5-8 4z"/>'],
  Play: ['#e14351','#ff8c9c','<rect x="1" y="4" width="22" height="16" rx="5"/><path fill="var(--light)" d="M1 9a5 5 0 0 1 5-5h12q4 0 5 4z"/><path fill="white" d="M10 8v8l6-4z"/>']
};
// 同一类别合并不同平台、不同年代的图标。按订阅常见语义优先区分通信、
// 传媒、服务商、地区、策略和自定义分组，不能按首个 UTF-16 码元截断表情。
const categories = {
  Plane:'✈🛩🛫🛬🛦🛧🛨🛪', Globe:'🌍🌎🌏🌐🗺', Sparkles:'✨🌟💫🔮🪄',
  Clapperboard:'🎬🎦🎞📽🎥📼',Send:'📲📨📩🕊',Cloud:'☁🌥⛅🌦🌤',Magnet:'🧲',
  AppWindow:'Ⓜ🪟',Apple:'🍎🍏',Target:'🎯🏹',Megaphone:'📣📢🔈🔉🔊📯',
  Zap:'⚡🔋🔌',Wind:'💨🌬',Rocket:'🚀🛸',Play:'▶⏯⏩⏭🔴', Layers:'📚🗂🗃🗄📑🗒',
  Shield:'🛡🔰',ShieldCheck:'✅☑✔🟢🟩',ShieldBan:'🚫⛔🚷🔞🛑🈲🚳🚭🚯🚱',
  CircleX:'❌❎✖⭕🔕🔇',Ban:'🈚🙅⏹',Lock:'🔒🔐🔏',LockOpen:'🔓🔑🗝',
  Eye:'👁👀🔎🔍',EyeOff:'🙈🫣',Link:'🔗⛓🖇📎',Network:'🖧🕸🪢',Route:'🛣🛤🚦🚥🚧',
  Waypoints:'🔁🔂🔃🔄🔙🔛🔜🔝🔚', Shuffle:'🔀', Scale:'⚖',Gauge:'⏱⏲⌛⏳⏰🕰',
  Clock:'🕐🕑🕒🕓🕔🕕🕖🕗🕘🕙🕚🕛🕜🕝🕞🕟🕠🕡🕢🕣🕤🕥🕦🕧',
  Activity:'📈📉📊📋💹',ChartNoAxesColumn:'📶',Wifi:'🛜',RadioTower:'📡🗼',
  Radio:'📻🎙',Tv:'📺🖥',Gamepad2:'🎮🕹👾🎲♟🀄🃏🧩🎴🎰', Music:'🎼🎵🎶🎹🎻🎺🎷🎸🥁🪕',
  Headphones:'🎧📀💿', Video:'📹📸📷',Film:'🎭🎪🍿',Mic:'🎤',Smartphone:'📱☎📞📟📠',
  Laptop:'💻⌨🖱🖲💽💾🖨',HardDrive:'🗜📦🧰',Bot:'🤖👽',Brain:'🧠🧬🧪🔬⚗🧫',
  MessageCircle:'💬🗨🗯💭🗣',Mail:'✉📧📮📤📥📫📪📬📭💌',MessagesSquare:'👥👤👪🫂🤝',
  Github:'🐙',Chrome:'🌀',ShoppingBag:'🛍💳🏪🏬',ShoppingCart:'🛒',Banknote:'💴💵💶💷💰💸🪙',
  Landmark:'🏦🏛🏤🏣',Building2:'🏢🏙🏨🏥🏫🏭🏗🏘🌇🌆🌃🌉🌁',House:'🏠🏡🏚🛖🛏',
  MapPin:'📍📌🧭',Flag:'🏁🚩🎏🏳🏴🎌', Mountain:'⛰🏔🌋🗻🏞🏕',
  Trees:'🌳🌴🌲🎄🌵🎋🍀🌱🌿☘🍃🪴🎍',Flower2:'🌸🌹🌷🌻🌼💐🥀🌺🪷💮',
  Fish:'🐟🐠🐡🦈🎣🐳🐋🐬',Bird:'🐦🦜🦉🐤🐧🦅🦆🐥🐣🐓🐔🦚🦢',
  PawPrint:'🐾🐼🐻🐨🦊🐯🦁🐵🙉🙊🐒🐭🐹🐷🐮🐰🐸🐲🐉🐘🦄🐴🐇🦌',
  Cat:'🐱🐈😺😸😹😻😼😽🙀😿😾',Dog:'🐕🐶🐩🦮', Bug:'🐞🐛🪲🪳🐝🦋🦟🐜🕷',
  Flame:'🔥🌶💥🧨🎇🎆',Sun:'☀🌞🔆🔅🌄🌅',Moon:'🌙🌛🌜🌝🌚🌕🌔🌑🌓🌗🌒🌖🌘🌌🪐',
  Snowflake:'❄☃⛄🌨🧊',Waves:'🌊💧💦🌧☔🌩⛈🌪', Rainbow:'🌈🎨🖌',Star:'⭐★☆🌠🔯',
  Heart:'💖💗💓❤🧡💛💚💙💜🤎🖤🤍💝💕💞💘💟🩵🩷🩶',Gem:'💎🔷🔹🔶🔸💍',
  Crown:'👑🏆🥇🥈🥉🎖🏅',Gift:'🎁🎀🎂🎉🎊🎈🧧',Coffee:'☕🍵🥛🧋🍺🍻🥂🍷🍹🍸',
  Utensils:'🍴🍽🍔🍕🍱🍜🍚🍙🍣🍲🥡🥢',Cherry:'🍒🍓🍊🍉🍌🍋🍇🍑🥝🍍🍅🍐🥭',
  Ship:'⛵🚢🛥🛳🚤🛶⚓🛟',TrainFront:'🚂🚄🚅🚇🚆🚈🚉🚊🚝🚋🚞🚃',
  Car:'🚗🚙🚘🚕🚐🚚🚛🏎🏍🚑🚒🚓🚖🚍🚌🚲🛵🛴🚨',Satellite:'🛰🚁',
  Settings:'⚙🛠🔧🔨⚒🔩⛏🧱',BookOpen:'📖📒📕📗📘📙📔📓📜📰🗞🎓',FileText:'📄📃📝✏🖊🖋✒',
  Folder:'📁📂🗳',Tag:'🏷🔖🎫🎟',Download:'⬇🔽⏬',Upload:'⬆🔼⏫',MoveRight:'➡↔↗↘⬅↖↙↪↩',
  MousePointer2:'👆👉👈👇☝🖐✋🤚🫵',ThumbsUp:'👍👌🤟🤘✌🤙🫶🙏🙌👏💪',
  Bell:'🔔🛎',TriangleAlert:'⚠❗❕‼⁉🚸☢☣',CircleHelp:'❓❔',Info:'ℹ💡🆕🆓🆔🆗🆒🆙',
  Trash2:'🗑🚮🧹',FerrisWheel:'🎡🎢🎠🏰🗽🗿🗾⛩',LifeBuoy:'🆘🆚⚽🏀🏐🏈⚾🎾🎱🏓🏸🥅',
  Smile:'😀😃😄😁😆😅😂🤣😊😍🥰🤩😇🙂🙃😉😋😎🤓🧐🤔🤗🥳🤫😴😜🥺🤪😈👻💀🤡👹👺',
  Circle:'🔵🟣⚪⚫🟡🟠🟤🔘', Square:'🟥🟨🟧🟦🟪🟫⬛⬜◼◻▪▫🔳🔲',
};
const colors = [
  ['#216ac9','#58aaff'],['#12896d','#4ed8b2'],['#7051bf','#bc92fa'],
  ['#c34b69','#ff93a8'],['#b8630b','#ffb94c'],['#127ca1','#5eceea']
];

module.exports = () => {
  const React = require('react'), {renderToStaticMarkup} = require('react-dom/server');
  const icons = require('lucide-react');
  return Object.entries(categories).map(([name,emoji],i)=>{
    const [color,light,art] = custom[name] || colors[i%colors.length];
    // 只保留几何图元，三种风格共享轮廓。常见组有单独绘制的双色路径，
    // 其余类别用浅色面和深色描边，以免丢失复杂图标中的小孔及折线。
    if (!icons[name]) throw new Error('Missing symbol '+name);
    const svg=renderToStaticMarkup(React.createElement(icons[name]));
    const paths=svg.slice(svg.indexOf('>')+1,svg.lastIndexOf('</svg>'));
    return [name,emoji,color,light,paths,art];
  });
};
