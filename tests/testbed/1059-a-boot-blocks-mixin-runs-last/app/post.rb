module Boot
  def title = :boot
end

module Sent
  def title = :sent

  def body = :sent
end

module Late
  def body = :late
end

module Extra
  def title = :extra
end

class Post
  def show
    title
    body
  end
end

Post.prepend(Sent)
