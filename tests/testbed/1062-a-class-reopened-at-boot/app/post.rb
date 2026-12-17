module Boot
  def title = :boot
end

module Own
  def title = :own
end

class Post
  prepend Own

  def title = :post

  def show = title
end

module Admin
  class Panel
    include Own

    def show = title
  end
end
