module Naming
  def label = :naming
end

module Auditable
  extend ActiveSupport::Concern

  def label = :auditable
end

module Trackable
  extend ActiveSupport::Concern

  include Auditable
  include Naming
end

module Plain
  include Auditable
  include Naming
end

class Post
  include Naming
  include Trackable

  def show = label
end

class Page
  include Naming
  include Plain
end

class Draft < Post
  prepend Trackable
end
