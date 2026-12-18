class Article
  module Meta
    def kind = :nested_meta
  end

  class << self
    prepend Meta
  end
end
