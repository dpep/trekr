module Voting
  def title = super.upcase

  def votes = 1
end

module Maybe
  def body = "maybe"
end

module Later
  def score = 1
end

after_initialize do
  reloadable_patch { Post.prepend(Voting) }

  Post.prepend(Maybe) if ENV["MAYBE"]
  on(:later) { Post.prepend(Later) }
end
