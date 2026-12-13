// SCOREBOARD_MODULE is the path of the original installed game module.
const game = require(process.env.SCOREBOARD_MODULE);
const [action, raw] = process.argv.slice(1);
const { scores } = JSON.parse(raw);
if (action === "best") console.log(JSON.stringify(game.best(scores)));
else if (action === "leaderboard") console.log(JSON.stringify(game.leaderboard(scores)));
else throw new Error("Unsupported operation");
