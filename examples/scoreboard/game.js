// Local scoreboard module exposed by a game to its companion tools.
exports.leaderboard = scores => [...scores].sort((a, b) => b.points - a.points);
exports.best = scores => exports.leaderboard(scores)[0] ?? null;
