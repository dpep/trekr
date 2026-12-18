class ConMailer < ActionMailer::Base
  include Linky

  def hi
    home_path
  end
end
